use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};

use crate::{
    auth::Auth,
    db,
    error::{ApiResult, AppError},
    state::AppState,
};

const DEFAULT_RETENTION_DAYS: i64 = 30;
const DEFAULT_MAX_ENTRIES: i64 = 5000;
const MAX_SUMMARY_CHARS: usize = 400;
const MAX_DETAIL_CHARS: usize = 12_000;

pub fn new_ai_trace_id() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    format!("T-{}", hex[..8].to_ascii_uppercase())
}

pub fn new_mcp_trace_id() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    format!("S-{}", hex[..8].to_ascii_uppercase())
}

pub struct RecordCallInput {
    pub tenant_id: String,
    pub kind: &'static str,
    pub trace_id: String,
    pub parent_id: String,
    pub seq: i64,
    pub direction: &'static str,
    pub client: String,
    pub actor: String,
    pub target: String,
    pub action: String,
    pub model: String,
    pub transport: String,
    pub status: &'static str,
    pub duration_ms: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub summary: String,
    pub request_detail: String,
    pub response_detail: String,
    pub ref_run_id: String,
}

impl Default for RecordCallInput {
    fn default() -> Self {
        Self {
            tenant_id: String::new(),
            kind: "ai",
            trace_id: String::new(),
            parent_id: String::new(),
            seq: 1,
            direction: "inbound",
            client: String::new(),
            actor: String::new(),
            target: String::new(),
            action: String::new(),
            model: String::new(),
            transport: String::new(),
            status: "success",
            duration_ms: 0,
            input_tokens: 0,
            output_tokens: 0,
            summary: String::new(),
            request_detail: String::new(),
            response_detail: String::new(),
            ref_run_id: String::new(),
        }
    }
}

fn redact_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        // Redact Bearer <token> (case-insensitive)
        let lower = rest.to_ascii_lowercase();
        let bearer_pos = lower.find("bearer ");
        let kf_pos = rest.find("kf_mcp_");
        let next_pos = match (bearer_pos, kf_pos) {
            (Some(a), Some(b)) => Some((a, a <= b)),
            (Some(a), None) => Some((a, true)),
            (None, Some(b)) => Some((b, false)),
            (None, None) => None,
        };
        let Some((pos, is_bearer)) = next_pos else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        if is_bearer {
            // Copy original "Bearer " prefix safely (ASCII length 7)
            if pos + 7 <= rest.len() {
                out.push_str(&rest[pos..pos + 7]);
                let after = &rest[pos + 7..];
                let tok_end = after
                    .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')' | ']' | '}'))
                    .unwrap_or(after.len());
                if tok_end > 0 {
                    out.push_str("***");
                }
                rest = &after[tok_end..];
            } else {
                out.push_str(&rest[pos..]);
                break;
            }
        } else {
            let after = &rest[pos..];
            let tok_end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            out.push_str("kf_mcp_***");
            rest = &after[tok_end..];
        }
    }
    out
}

pub fn sanitize_detail(raw: &str, max_chars: usize) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let redacted = redact_tokens(raw);
    let mut iter = redacted.char_indices();
    if let Some((idx, _)) = iter.nth(max_chars) {
        let mut s = redacted[..idx].to_string();
        s.push_str("\n…（已截断）");
        s
    } else {
        redacted
    }
}

pub async fn load_policy(pool: &sqlx::PgPool, tenant_id: &str) -> (i64, i64) {
    let row = sqlx::query("SELECT retention_days, max_entries FROM call_log_policy WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    if let Some(r) = row {
        let days = db::col_i64(&r, "retention_days").clamp(1, 365);
        let max_e = db::col_i64(&r, "max_entries").clamp(100, 50_000);
        (days, max_e)
    } else {
        (DEFAULT_RETENTION_DAYS, DEFAULT_MAX_ENTRIES)
    }
}

pub async fn prune_tenant_logs(pool: &sqlx::PgPool, tenant_id: &str, kind: &str) {
    let (days, max_entries) = load_policy(pool, tenant_id).await;
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(days))
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string();
    let _ = sqlx::query("DELETE FROM ai_mcp_call_log WHERE tenant_id = $1 AND kind = $2 AND created_at < $3")
        .bind(tenant_id)
        .bind(kind)
        .bind(&cutoff)
        .execute(pool)
        .await;
    let _ = sqlx::query(
        "DELETE FROM ai_mcp_call_log
         WHERE id IN (
           SELECT id FROM ai_mcp_call_log
           WHERE tenant_id = $1 AND kind = $2
           ORDER BY created_at DESC, seq DESC
           OFFSET $3
         )",
    )
    .bind(tenant_id)
    .bind(kind)
    .bind(max_entries)
    .execute(pool)
    .await;
}

pub async fn record_call(s: &Arc<AppState>, input: RecordCallInput) -> String {
    let id = db::new_id();
    let tenant_id = if input.tenant_id.trim().is_empty() {
        "default".to_string()
    } else {
        input.tenant_id
    };
    let trace_id = if input.trace_id.trim().is_empty() {
        if input.kind == "mcp" { new_mcp_trace_id() } else { new_ai_trace_id() }
    } else {
        input.trace_id
    };
    let summary = sanitize_detail(&input.summary, MAX_SUMMARY_CHARS);
    let req_detail = sanitize_detail(&input.request_detail, MAX_DETAIL_CHARS);
    let resp_detail = sanitize_detail(&input.response_detail, MAX_DETAIL_CHARS);
    let now = db::now_ts();

    let res = sqlx::query(
        "INSERT INTO ai_mcp_call_log
         (id, tenant_id, kind, trace_id, parent_id, seq, direction, client, actor, target, action, model, transport, status, duration_ms, input_tokens, output_tokens, summary, request_detail, response_detail, ref_run_id, created_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22)",
    )
    .bind(&id)
    .bind(&tenant_id)
    .bind(input.kind)
    .bind(&trace_id)
    .bind(&input.parent_id)
    .bind(input.seq)
    .bind(input.direction)
    .bind(truncate_plain(&input.client, 128))
    .bind(truncate_plain(&input.actor, 128))
    .bind(truncate_plain(&input.target, 255))
    .bind(truncate_plain(&input.action, 128))
    .bind(truncate_plain(&input.model, 128))
    .bind(truncate_plain(&input.transport, 32))
    .bind(input.status)
    .bind(input.duration_ms.max(0))
    .bind(input.input_tokens.max(0))
    .bind(input.output_tokens.max(0))
    .bind(&summary)
    .bind(&req_detail)
    .bind(&resp_detail)
    .bind(truncate_plain(&input.ref_run_id, 36))
    .bind(&now)
    .execute(&s.db)
    .await;

    if let Err(e) = res {
        tracing::warn!("call_log write failed: {e}");
    } else if input.seq <= 1 || rand::random::<u8>() < 8 {
        prune_tenant_logs(&s.db, &tenant_id, input.kind).await;
    }
    id
}

fn truncate_plain(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    collected
}

fn row_to_call_log(r: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": db::col_str(r, "id"),
        "kind": db::col_str(r, "kind"),
        "trace_id": db::col_str(r, "trace_id"),
        "parent_id": db::col_str(r, "parent_id"),
        "seq": db::col_i64(r, "seq"),
        "direction": db::col_str(r, "direction"),
        "client": db::col_str(r, "client"),
        "actor": db::col_str(r, "actor"),
        "target": db::col_str(r, "target"),
        "action": db::col_str(r, "action"),
        "model": db::col_str(r, "model"),
        "transport": db::col_str(r, "transport"),
        "status": db::col_str(r, "status"),
        "duration_ms": db::col_i64(r, "duration_ms"),
        "input_tokens": db::col_i64(r, "input_tokens"),
        "output_tokens": db::col_i64(r, "output_tokens"),
        "summary": db::col_str(r, "summary"),
        "request_detail": db::col_str(r, "request_detail"),
        "response_detail": db::col_str(r, "response_detail"),
        "ref_run_id": db::col_str(r, "ref_run_id"),
        "created_at": db::col_str(r, "created_at"),
    })
}

pub async fn list_call_logs(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let kind = match q.get("kind").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("mcp") => "mcp",
        _ => "ai",
    };
    let page = q.get("page").and_then(|v| v.parse::<i64>().ok()).unwrap_or(1).max(1);
    let page_size = q.get("page_size").and_then(|v| v.parse::<i64>().ok()).unwrap_or(30).clamp(1, 100);
    let offset = (page - 1) * page_size;
    let kw = q.get("q").map(|v| v.trim().to_string()).unwrap_or_default();
    let status = q.get("status").map(|v| v.trim().to_string()).unwrap_or_default();
    let target = q.get("target").map(|v| v.trim().to_string()).unwrap_or_default();
    let trace_id = q.get("trace_id").map(|v| v.trim().to_string()).unwrap_or_default();

    let mut where_sql = "tenant_id = $1 AND kind = $2".to_string();
    let mut binds: Vec<String> = vec![auth.tenant_id.clone(), kind.to_string()];
    let mut pos = 3;

    if !status.is_empty() {
        where_sql.push_str(&format!(" AND status = ${pos}"));
        binds.push(status);
        pos += 1;
    }
    if !target.is_empty() {
        where_sql.push_str(&format!(" AND target = ${pos}"));
        binds.push(target);
        pos += 1;
    }
    if !trace_id.is_empty() {
        where_sql.push_str(&format!(" AND trace_id = ${pos}"));
        binds.push(trace_id);
        pos += 1;
    }
    if !kw.is_empty() {
        where_sql.push_str(&format!(
            " AND (trace_id ILIKE ${pos} OR target ILIKE ${pos} OR action ILIKE ${pos} OR summary ILIKE ${pos} OR client ILIKE ${pos} OR actor ILIKE ${pos} OR model ILIKE ${pos})"
        ));
        binds.push(format!("%{kw}%"));
        pos += 1;
    }

    let count_sql = format!("SELECT COUNT(*)::BIGINT AS cnt FROM ai_mcp_call_log WHERE {where_sql}");
    let mut cq = sqlx::query(&count_sql);
    for b in &binds {
        cq = cq.bind(b);
    }
    let total = cq.fetch_one(&s.db).await.map(|r| db::col_i64(&r, "cnt")).unwrap_or(0);

    let list_sql = format!(
        "SELECT * FROM ai_mcp_call_log WHERE {where_sql} ORDER BY created_at DESC, seq DESC LIMIT ${pos} OFFSET ${}",
        pos + 1
    );
    let mut lq = sqlx::query(&list_sql);
    for b in &binds {
        lq = lq.bind(b);
    }
    lq = lq.bind(page_size).bind(offset);
    let rows = lq.fetch_all(&s.db).await?;
    let items: Vec<Value> = rows.iter().map(row_to_call_log).collect();

    let ai_count = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM ai_mcp_call_log WHERE tenant_id = $1 AND kind = 'ai'")
        .bind(&auth.tenant_id)
        .fetch_one(&s.db)
        .await
        .map(|r| db::col_i64(&r, "cnt"))
        .unwrap_or(0);
    let mcp_count = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM ai_mcp_call_log WHERE tenant_id = $1 AND kind = 'mcp'")
        .bind(&auth.tenant_id)
        .fetch_one(&s.db)
        .await
        .map(|r| db::col_i64(&r, "cnt"))
        .unwrap_or(0);

    let trows = sqlx::query(
        "SELECT DISTINCT target FROM ai_mcp_call_log
         WHERE tenant_id = $1 AND kind = $2 AND target <> ''
         ORDER BY target ASC LIMIT 60",
    )
    .bind(&auth.tenant_id)
    .bind(kind)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let targets: Vec<String> = trows.iter().map(|r| db::col_str(r, "target")).filter(|t| !t.is_empty()).collect();

    let (retention_days, max_entries) = load_policy(&s.db, &auth.tenant_id).await;

    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
        "ai_count": ai_count,
        "mcp_count": mcp_count,
        "targets": targets,
        "policy": {
            "retention_days": retention_days,
            "max_entries": max_entries,
        },
        "is_admin": auth.role == "admin",
    })))
}

pub async fn get_trace_timeline(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Path((kind_raw, trace_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let kind = match kind_raw.trim().to_ascii_lowercase().as_str() {
        "mcp" => "mcp",
        "ai" => "ai",
        _ => return Err(AppError::bad("无效的通道类型，仅支持 ai 或 mcp")),
    };
    let tid = trace_id.trim();
    if tid.is_empty() {
        return Err(AppError::bad("trace_id 不能为空"));
    }
    let rows = sqlx::query(
        "SELECT * FROM ai_mcp_call_log
         WHERE tenant_id = $1 AND kind = $2 AND trace_id = $3
         ORDER BY created_at ASC, seq ASC",
    )
    .bind(&auth.tenant_id)
    .bind(kind)
    .bind(tid)
    .fetch_all(&s.db)
    .await?;

    let mut total_duration_ms = 0i64;
    let mut status_counts: HashMap<String, i64> = HashMap::new();
    let mut steps = Vec::with_capacity(rows.len());
    for r in &rows {
        let dur = db::col_i64(r, "duration_ms");
        let st = db::col_str(r, "status");
        total_duration_ms += dur;
        *status_counts.entry(st).or_insert(0) += 1;
        steps.push(row_to_call_log(r));
    }

    Ok(Json(json!({
        "kind": kind,
        "trace_id": tid,
        "total_duration_ms": total_duration_ms,
        "step_count": steps.len(),
        "status_counts": status_counts,
        "steps": steps,
    })))
}

#[derive(Deserialize)]
pub struct UpdatePolicyReq {
    pub retention_days: i64,
    pub max_entries: i64,
}

pub async fn update_policy(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<UpdatePolicyReq>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let days = req.retention_days.clamp(1, 365);
    let max_entries = req.max_entries.clamp(100, 50_000);
    let now = db::now_ts();
    sqlx::query(
        "INSERT INTO call_log_policy (tenant_id, retention_days, max_entries, updated_at)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (tenant_id) DO UPDATE SET
           retention_days = EXCLUDED.retention_days,
           max_entries = EXCLUDED.max_entries,
           updated_at = EXCLUDED.updated_at",
    )
    .bind(&auth.tenant_id)
    .bind(days)
    .bind(max_entries)
    .bind(&now)
    .execute(&s.db)
    .await?;

    prune_tenant_logs(&s.db, &auth.tenant_id, "ai").await;
    prune_tenant_logs(&s.db, &auth.tenant_id, "mcp").await;
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "call_logs.policy",
        "call_log_policy",
        &auth.tenant_id,
        "ok",
        &format!("retention_days={days}, max_entries={max_entries}"),
    )
    .await;

    Ok(Json(json!({
        "ok": true,
        "retention_days": days,
        "max_entries": max_entries,
    })))
}

pub async fn clear_call_logs(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let kind_opt = q.get("kind").map(|v| v.trim().to_ascii_lowercase());
    let deleted = match kind_opt.as_deref() {
        Some("ai") | Some("mcp") => {
            let k = kind_opt.as_deref().unwrap();
            let res = sqlx::query("DELETE FROM ai_mcp_call_log WHERE tenant_id = $1 AND kind = $2")
                .bind(&auth.tenant_id)
                .bind(k)
                .execute(&s.db)
                .await?;
            res.rows_affected()
        }
        _ => {
            let res = sqlx::query("DELETE FROM ai_mcp_call_log WHERE tenant_id = $1")
                .bind(&auth.tenant_id)
                .execute(&s.db)
                .await?;
            res.rows_affected()
        }
    };
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "call_logs.clear",
        "ai_mcp_call_log",
        kind_opt.as_deref().unwrap_or("all"),
        "ok",
        &format!("deleted={deleted}"),
    )
    .await;
    Ok(Json(json!({ "ok": true, "deleted": deleted })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_ids_follow_kunterminal_prefixes() {
        let ai_id = new_ai_trace_id();
        assert!(ai_id.starts_with("T-"));
        assert_eq!(ai_id.len(), 10);
        assert!(ai_id[2..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));

        let mcp_id = new_mcp_trace_id();
        assert!(mcp_id.starts_with("S-"));
        assert_eq!(mcp_id.len(), 10);
        assert!(mcp_id[2..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
    }

    #[test]
    fn sanitize_redacts_secrets_and_truncates_utf8() {
        let raw = "Authorization: Bearer secret_abc123; token=kf_mcp_0123456789abcdef ok";
        let clean = sanitize_detail(raw, 200);
        assert!(!clean.contains("secret_abc123"));
        assert!(!clean.contains("0123456789abcdef"));
        assert!(clean.contains("Bearer ***"));
        assert!(clean.contains("kf_mcp_***"));

        let cjk = "你好世界测试截断";
        let cut = sanitize_detail(cjk, 4);
        assert!(cut.starts_with("你好世界"));
        assert!(cut.contains("已截断"));
    }
}
