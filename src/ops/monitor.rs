use axum::{
    extract::{Path, Query, State},
    Json,
};
use chrono::{NaiveDateTime, Utc};
use futures::StreamExt;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

use crate::{auth::Auth, db, error::{ApiResult, AppError}, state::AppState};

static IN_FLIGHT: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub ok: bool,
    pub status_code: i64,
    pub latency_ms: i64,
    pub error: String,
}

pub async fn probe_once(
    http: &reqwest::Client,
    kind: &str,
    target: &str,
    method: &str,
    expected_status: i64,
    expected_contains: &str,
    timeout_secs: u64,
) -> ProbeOutcome {
    let target = target.trim();
    let timeout = Duration::from_secs(timeout_secs.clamp(2, 30));
    let started = Instant::now();

    if kind == "tcp" {
        let addr = target.strip_prefix("tcp://").unwrap_or(target).trim();
        if addr.is_empty() || !addr.contains(':') {
            return ProbeOutcome {
                ok: false,
                status_code: 0,
                latency_ms: 0,
                error: "TCP 目标需为 host:port 格式".into(),
            };
        }
        return match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr)).await {
            Ok(Ok(_stream)) => ProbeOutcome {
                ok: true,
                status_code: 0,
                latency_ms: started.elapsed().as_millis() as i64,
                error: String::new(),
            },
            Ok(Err(e)) => ProbeOutcome {
                ok: false,
                status_code: 0,
                latency_ms: started.elapsed().as_millis() as i64,
                error: format!("TCP 连接失败: {e}"),
            },
            Err(_) => ProbeOutcome {
                ok: false,
                status_code: 0,
                latency_ms: started.elapsed().as_millis() as i64,
                error: format!("TCP 连接超时 (>{}s)", timeout.as_secs()),
            },
        };
    }

    if !target.starts_with("http://") && !target.starts_with("https://") {
        return ProbeOutcome {
            ok: false,
            status_code: 0,
            latency_ms: 0,
            error: "HTTP 目标必须以 http:// 或 https:// 开头".into(),
        };
    }
    let req_method = match method.trim().to_ascii_uppercase().as_str() {
        "HEAD" => Method::HEAD,
        "POST" => Method::POST,
        _ => Method::GET,
    };
    let is_head = req_method == Method::HEAD;

    let resp = match http.request(req_method, target).timeout(timeout).send().await {
        Ok(r) => r,
        Err(e) => {
            return ProbeOutcome {
                ok: false,
                status_code: 0,
                latency_ms: started.elapsed().as_millis() as i64,
                error: if e.is_timeout() {
                    format!("请求超时 (>{}s)", timeout.as_secs())
                } else {
                    format!("请求失败: {e}")
                },
            };
        }
    };
    let code = resp.status().as_u16() as i64;
    let status_ok = if expected_status > 0 {
        code == expected_status
    } else {
        (200..400).contains(&code)
    };
    if !status_ok {
        return ProbeOutcome {
            ok: false,
            status_code: code,
            latency_ms: started.elapsed().as_millis() as i64,
            error: if expected_status > 0 {
                format!("HTTP 状态码不符: 期望 {expected_status}, 实际 {code}")
            } else {
                format!("HTTP 状态码异常: {code}")
            },
        };
    }

    let needle = expected_contains.trim();
    if !needle.is_empty() && !is_head {
        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(item) = stream.next().await {
            match item {
                Ok(chunk) => {
                    let remain = 262_144usize.saturating_sub(buf.len());
                    if remain == 0 {
                        break;
                    }
                    let take = chunk.len().min(remain);
                    buf.extend_from_slice(&chunk[..take]);
                    if buf.len() >= 262_144 {
                        break;
                    }
                }
                Err(e) => {
                    return ProbeOutcome {
                        ok: false,
                        status_code: code,
                        latency_ms: started.elapsed().as_millis() as i64,
                        error: format!("读取响应体失败: {e}"),
                    };
                }
            }
        }
        let body = String::from_utf8_lossy(&buf);
        if !body.contains(needle) {
            return ProbeOutcome {
                ok: false,
                status_code: code,
                latency_ms: started.elapsed().as_millis() as i64,
                error: format!("响应内容未包含期望关键字「{needle}」"),
            };
        }
    }

    ProbeOutcome {
        ok: true,
        status_code: code,
        latency_ms: started.elapsed().as_millis() as i64,
        error: String::new(),
    }
}

pub fn compute_next_state(
    prev_status: &str,
    prev_fails: i64,
    fail_threshold: i64,
    ok: bool,
) -> (String, i64, Option<&'static str>) {
    if ok {
        let alert = if prev_status == "down" {
            Some("monitor.recovered")
        } else {
            None
        };
        ("up".to_string(), 0, alert)
    } else {
        let fails = prev_fails.saturating_add(1);
        if fails >= fail_threshold.max(1) {
            let alert = if prev_status != "down" {
                Some("monitor.down")
            } else {
                None
            };
            ("down".to_string(), fails, alert)
        } else {
            ("degraded".to_string(), fails, None)
        }
    }
}

pub fn compute_stats(checks: &[(bool, i64)]) -> (f64, i64, i64) {
    if checks.is_empty() {
        return (100.0, 0, 0);
    }
    let total = checks.len();
    let ok_cnt = checks.iter().filter(|(ok, _)| *ok).count();
    let uptime = ((ok_cnt as f64 / total as f64) * 10000.0).round() / 100.0;
    let mut latencies: Vec<i64> = checks.iter().map(|(_, ms)| *ms).collect();
    let avg = (latencies.iter().sum::<i64>() as f64 / total as f64).round() as i64;
    latencies.sort_unstable();
    let p95_idx = (((total as f64) * 0.95).ceil() as usize).saturating_sub(1).min(total - 1);
    let p95 = latencies[p95_idx];
    (uptime, avg, p95)
}

pub async fn execute_monitor_check(
    state: &Arc<AppState>,
    row: &sqlx::postgres::PgRow,
) -> (ProbeOutcome, String, i64, String) {
    let id = db::col_str(row, "id");
    let tenant_id = db::col_str(row, "tenant_id");
    let project_id = db::col_str(row, "project_id");
    let environment_id = db::col_str(row, "environment_id");
    let name = db::col_str(row, "name");
    let kind = db::col_str(row, "kind");
    let target = db::col_str(row, "target");
    let method = db::col_str(row, "method");
    let expected_status = db::col_i64(row, "expected_status");
    let expected_contains = db::col_str(row, "expected_contains");
    let timeout_secs = db::col_i64(row, "timeout_secs").clamp(2, 30) as u64;
    let fail_threshold = db::col_i64(row, "fail_threshold").clamp(1, 10);
    let prev_status = db::col_str(row, "status");
    let prev_fails = db::col_i64(row, "consecutive_fails");

    let outcome = probe_once(
        &state.http,
        &kind,
        &target,
        &method,
        expected_status,
        &expected_contains,
        timeout_secs,
    )
    .await;
    let (next_status, next_fails, alert_event) =
        compute_next_state(&prev_status, prev_fails, fail_threshold, outcome.ok);
    let checked_at = db::now_ts();

    let _ = sqlx::query(
        "INSERT INTO monitor_check (id, tenant_id, monitor_id, ok, status_code, latency_ms, error, checked_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(db::new_id())
    .bind(&tenant_id)
    .bind(&id)
    .bind(if outcome.ok { 1 } else { 0 })
    .bind(outcome.status_code)
    .bind(outcome.latency_ms)
    .bind(&outcome.error)
    .bind(&checked_at)
    .execute(&state.db)
    .await;

    let _ = sqlx::query(
        "UPDATE monitor_target SET status = $1, consecutive_fails = $2, last_latency_ms = $3, \
         last_status_code = $4, last_error = $5, last_checked_at = $6, updated_at = $6 WHERE id = $7",
    )
    .bind(&next_status)
    .bind(next_fails)
    .bind(outcome.latency_ms)
    .bind(outcome.status_code)
    .bind(&outcome.error)
    .bind(&checked_at)
    .bind(&id)
    .execute(&state.db)
    .await;

    let _ = sqlx::query(
        "DELETE FROM monitor_check WHERE monitor_id = $1 AND id NOT IN \
         (SELECT id FROM monitor_check WHERE monitor_id = $1 ORDER BY checked_at DESC LIMIT 500)",
    )
    .bind(&id)
    .execute(&state.db)
    .await;

    if let Some(event) = alert_event {
        let project_name = if !project_id.is_empty() {
            sqlx::query("SELECT name FROM project WHERE id = $1")
                .bind(&project_id)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten()
                .map(|r| db::col_str(&r, "name"))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let env_name = if !environment_id.is_empty() {
            sqlx::query("SELECT name FROM environment WHERE id = $1")
                .bind(&environment_id)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten()
                .map(|r| db::col_str(&r, "name"))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let mut payload = json!({
            "monitor_id": id,
            "monitor_name": name,
            "target": target,
            "status_code": outcome.status_code,
            "latency_ms": outcome.latency_ms,
            "consecutive_fails": next_fails,
            "error": if outcome.error.is_empty() { Value::Null } else { Value::String(outcome.error.clone()) },
        });
        if !project_name.is_empty() {
            payload["project_name"] = Value::String(project_name);
        }
        if !env_name.is_empty() {
            payload["env_name"] = Value::String(env_name);
        }
        db::audit(
            &state.db,
            &tenant_id,
            "system:monitor",
            event,
            "monitor_target",
            &id,
            if event == "monitor.recovered" { "ok" } else { "failed" },
            &format!("{name} ({target}) status={next_status} err={}", outcome.error),
        )
        .await;
        crate::engine::fire_alerts(state, &tenant_id, event, &payload).await;
    }

    (outcome, next_status, next_fails, checked_at)
}

pub async fn run_due_monitors(state: &Arc<AppState>) {
    let rows = match sqlx::query("SELECT * FROM monitor_target WHERE enabled = 1")
        .fetch_all(&state.db)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("monitor query failed: {e}");
            return;
        }
    };
    let now = Utc::now().naive_utc();
    for row in rows {
        let id = db::col_str(&row, "id");
        let interval = db::col_i64(&row, "interval_secs").clamp(30, 3600);
        let last = db::col_str(&row, "last_checked_at");
        let due = if last.is_empty() {
            true
        } else {
            match NaiveDateTime::parse_from_str(&last, "%Y-%m-%d %H:%M:%S%.3f") {
                Ok(dt) => (now - dt).num_seconds() >= interval,
                Err(_) => true,
            }
        };
        if !due {
            continue;
        }
        {
            let mut g = IN_FLIGHT.lock().await;
            if g.contains(&id) {
                continue;
            }
            g.insert(id.clone());
        }
        let st = state.clone();
        tokio::spawn(async move {
            let _ = execute_monitor_check(&st, &row).await;
            IN_FLIGHT.lock().await.remove(&id);
        });
    }
}

fn monitor_row_json(r: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": db::col_str(r, "id"),
        "project_id": db::col_str(r, "project_id"),
        "environment_id": db::col_str(r, "environment_id"),
        "project_name": db::col_opt(r, "project_name").unwrap_or_default(),
        "env_name": db::col_opt(r, "env_name").unwrap_or_default(),
        "name": db::col_str(r, "name"),
        "kind": db::col_str(r, "kind"),
        "target": db::col_str(r, "target"),
        "method": db::col_str(r, "method"),
        "expected_status": db::col_i64(r, "expected_status"),
        "expected_contains": db::col_str(r, "expected_contains"),
        "interval_secs": db::col_i64(r, "interval_secs"),
        "timeout_secs": db::col_i64(r, "timeout_secs"),
        "fail_threshold": db::col_i64(r, "fail_threshold"),
        "enabled": db::col_i64(r, "enabled") != 0,
        "status": db::col_str(r, "status"),
        "consecutive_fails": db::col_i64(r, "consecutive_fails"),
        "last_latency_ms": db::col_i64(r, "last_latency_ms"),
        "last_status_code": db::col_i64(r, "last_status_code"),
        "last_error": db::col_str(r, "last_error"),
        "last_checked_at": db::col_str(r, "last_checked_at"),
        "created_at": db::col_str(r, "created_at"),
        "updated_at": db::col_str(r, "updated_at"),
    })
}

pub async fn list_monitors(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let rows = sqlx::query(
        "SELECT m.*, p.name AS project_name, e.name AS env_name \
         FROM monitor_target m \
         LEFT JOIN project p ON p.id = m.project_id \
         LEFT JOIN environment e ON e.id = m.environment_id \
         WHERE m.tenant_id = $1 \
         ORDER BY m.created_at DESC",
    )
    .bind(&auth.tenant_id)
    .fetch_all(&s.db)
    .await?;

    let recent_rows = sqlx::query(
        "SELECT monitor_id, ok, latency_ms, status_code, checked_at FROM (\
           SELECT monitor_id, ok, latency_ms, status_code, checked_at, \
           ROW_NUMBER() OVER (PARTITION BY monitor_id ORDER BY checked_at DESC) AS rn \
           FROM monitor_check WHERE tenant_id = $1\
         ) t WHERE rn <= 20 ORDER BY checked_at ASC",
    )
    .bind(&auth.tenant_id)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();

    let mut recent_map: HashMap<String, Vec<Value>> = HashMap::new();
    for rr in &recent_rows {
        let mid = db::col_str(rr, "monitor_id");
        recent_map.entry(mid).or_default().push(json!({
            "ok": db::col_i64(rr, "ok") != 0,
            "latency_ms": db::col_i64(rr, "latency_ms"),
            "status_code": db::col_i64(rr, "status_code"),
            "checked_at": db::col_str(rr, "checked_at"),
        }));
    }

    let cutoff = (Utc::now() - chrono::Duration::hours(24))
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string();
    let uptime_rows = sqlx::query(
        "SELECT monitor_id, COUNT(*)::BIGINT AS total, \
         SUM(CASE WHEN ok = 1 THEN 1 ELSE 0 END)::BIGINT AS ok_cnt \
         FROM monitor_check WHERE tenant_id = $1 AND checked_at >= $2 GROUP BY monitor_id",
    )
    .bind(&auth.tenant_id)
    .bind(&cutoff)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();

    let mut uptime_map: HashMap<String, f64> = HashMap::new();
    for ur in &uptime_rows {
        let mid = db::col_str(ur, "monitor_id");
        let total = db::col_i64(ur, "total");
        let ok_cnt = db::col_i64(ur, "ok_cnt");
        if total > 0 {
            let pct = ((ok_cnt as f64 / total as f64) * 10000.0).round() / 100.0;
            uptime_map.insert(mid, pct);
        }
    }

    let out: Vec<Value> = rows
        .iter()
        .map(|r| {
            let id = db::col_str(r, "id");
            let mut obj = monitor_row_json(r);
            if let Some(m) = obj.as_object_mut() {
                m.insert(
                    "recent".into(),
                    Value::Array(recent_map.remove(&id).unwrap_or_default()),
                );
                m.insert(
                    "uptime_24h".into(),
                    uptime_map.get(&id).copied().map(|v| json!(v)).unwrap_or(Value::Null),
                );
            }
            obj
        })
        .collect();
    Ok(Json(Value::Array(out)))
}

#[derive(Deserialize)]
pub struct MonitorReq {
    pub name: String,
    pub kind: Option<String>,
    pub target: String,
    pub method: Option<String>,
    pub expected_status: Option<i64>,
    pub expected_contains: Option<String>,
    pub interval_secs: Option<i64>,
    pub timeout_secs: Option<i64>,
    pub fail_threshold: Option<i64>,
    pub enabled: Option<bool>,
    pub project_id: Option<String>,
    pub environment_id: Option<String>,
}

fn validate_monitor_req(req: &MonitorReq) -> Result<(String, String, String, String, i64, String, i64, i64, i64, bool, String, String), AppError> {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::bad("请填写监控项名称"));
    }
    let kind = req.kind.as_deref().unwrap_or("http").trim().to_ascii_lowercase();
    if !matches!(kind.as_str(), "http" | "tcp") {
        return Err(AppError::bad("监控协议仅支持 http / tcp"));
    }
    let target = req.target.trim().to_string();
    if kind == "http" && !target.starts_with("http://") && !target.starts_with("https://") {
        return Err(AppError::bad("HTTP 监控目标必须以 http:// 或 https:// 开头"));
    }
    if kind == "tcp" {
        let addr = target.strip_prefix("tcp://").unwrap_or(&target).trim();
        if addr.is_empty() || !addr.contains(':') {
            return Err(AppError::bad("TCP 监控目标需为 host:port 格式"));
        }
    }
    let method = req.method.as_deref().unwrap_or("GET").trim().to_ascii_uppercase();
    let method = match method.as_str() {
        "HEAD" => "HEAD".to_string(),
        "POST" => "POST".to_string(),
        _ => "GET".to_string(),
    };
    let expected_status = req.expected_status.unwrap_or(200).clamp(0, 599);
    let expected_contains = req.expected_contains.as_deref().unwrap_or("").trim().to_string();
    let interval_secs = req.interval_secs.unwrap_or(60).clamp(30, 3600);
    let timeout_secs = req.timeout_secs.unwrap_or(10).clamp(2, 30);
    let fail_threshold = req.fail_threshold.unwrap_or(2).clamp(1, 10);
    let enabled = req.enabled.unwrap_or(true);
    let project_id = req.project_id.as_deref().unwrap_or("").trim().to_string();
    let environment_id = req.environment_id.as_deref().unwrap_or("").trim().to_string();
    Ok((name, kind, target, method, expected_status, expected_contains, interval_secs, timeout_secs, fail_threshold, enabled, project_id, environment_id))
}

pub async fn create_monitor(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<MonitorReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let (name, kind, target, method, expected_status, expected_contains, interval_secs, timeout_secs, fail_threshold, enabled, project_id, environment_id) =
        validate_monitor_req(&req)?;
    let id = db::new_id();
    let now = db::now_ts();
    sqlx::query(
        "INSERT INTO monitor_target (id, tenant_id, project_id, environment_id, name, kind, target, method, \
         expected_status, expected_contains, interval_secs, timeout_secs, fail_threshold, enabled, \
         status, consecutive_fails, last_latency_ms, last_status_code, last_error, last_checked_at, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 'unknown', 0, 0, 0, '', '', $15, $15)",
    )
    .bind(&id)
    .bind(&auth.tenant_id)
    .bind(&project_id)
    .bind(&environment_id)
    .bind(&name)
    .bind(&kind)
    .bind(&target)
    .bind(&method)
    .bind(expected_status)
    .bind(&expected_contains)
    .bind(interval_secs)
    .bind(timeout_secs)
    .bind(fail_threshold)
    .bind(if enabled { 1 } else { 0 })
    .bind(&now)
    .execute(&s.db)
    .await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "monitor.create", "monitor_target", &id, "ok", &format!("{name} ({kind}: {target})")).await;
    Ok(Json(json!({ "id": id })))
}

pub async fn update_monitor(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Path(id): Path<String>,
    Json(req): Json<MonitorReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let (name, kind, target, method, expected_status, expected_contains, interval_secs, timeout_secs, fail_threshold, enabled, project_id, environment_id) =
        validate_monitor_req(&req)?;
    let r = sqlx::query(
        "UPDATE monitor_target SET project_id = $1, environment_id = $2, name = $3, kind = $4, target = $5, method = $6, \
         expected_status = $7, expected_contains = $8, interval_secs = $9, timeout_secs = $10, fail_threshold = $11, \
         enabled = $12, updated_at = $13 WHERE id = $14 AND tenant_id = $15",
    )
    .bind(&project_id)
    .bind(&environment_id)
    .bind(&name)
    .bind(&kind)
    .bind(&target)
    .bind(&method)
    .bind(expected_status)
    .bind(&expected_contains)
    .bind(interval_secs)
    .bind(timeout_secs)
    .bind(fail_threshold)
    .bind(if enabled { 1 } else { 0 })
    .bind(db::now_ts())
    .bind(&id)
    .bind(&auth.tenant_id)
    .execute(&s.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::not_found("监控目标不存在"));
    }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "monitor.update", "monitor_target", &id, "ok", &format!("{name} ({kind}: {target})")).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_monitor(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let r = sqlx::query("DELETE FROM monitor_target WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::not_found("监控目标不存在"));
    }
    let _ = sqlx::query("DELETE FROM monitor_check WHERE monitor_id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "monitor.delete", "monitor_target", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn check_monitor_now(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT * FROM monitor_target WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(|| AppError::not_found("监控目标不存在"))?;
    let (outcome, next_status, next_fails, checked_at) = execute_monitor_check(&s, &row).await;
    Ok(Json(json!({
        "ok": outcome.ok,
        "status": next_status,
        "consecutive_fails": next_fails,
        "status_code": outcome.status_code,
        "latency_ms": outcome.latency_ms,
        "error": outcome.error,
        "checked_at": checked_at,
    })))
}

pub async fn monitor_history(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(60)
        .clamp(1, 200);
    let mrow = sqlx::query(
        "SELECT m.*, p.name AS project_name, e.name AS env_name \
         FROM monitor_target m \
         LEFT JOIN project p ON p.id = m.project_id \
         LEFT JOIN environment e ON e.id = m.environment_id \
         WHERE m.id = $1 AND m.tenant_id = $2",
    )
    .bind(&id)
    .bind(&auth.tenant_id)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::not_found("监控目标不存在"))?;
    let check_rows = sqlx::query(
        "SELECT id, ok, status_code, latency_ms, error, checked_at \
         FROM monitor_check WHERE monitor_id = $1 AND tenant_id = $2 \
         ORDER BY checked_at DESC LIMIT $3",
    )
    .bind(&id)
    .bind(&auth.tenant_id)
    .bind(limit)
    .fetch_all(&s.db)
    .await?;

    let pairs: Vec<(bool, i64)> = check_rows
        .iter()
        .map(|r| (db::col_i64(r, "ok") != 0, db::col_i64(r, "latency_ms")))
        .collect();
    let ok_count = pairs.iter().filter(|(ok, _)| *ok).count();
    let (uptime_pct, avg_latency_ms, p95_latency_ms) = compute_stats(&pairs);

    let checks: Vec<Value> = check_rows
        .iter()
        .map(|r| {
            json!({
                "id": db::col_str(r, "id"),
                "ok": db::col_i64(r, "ok") != 0,
                "status_code": db::col_i64(r, "status_code"),
                "latency_ms": db::col_i64(r, "latency_ms"),
                "error": db::col_str(r, "error"),
                "checked_at": db::col_str(r, "checked_at"),
            })
        })
        .collect();

    Ok(Json(json!({
        "monitor": monitor_row_json(&mrow),
        "checks": checks,
        "stats": {
            "total": pairs.len(),
            "ok_count": ok_count,
            "uptime_pct": uptime_pct,
            "avg_latency_ms": avg_latency_ms,
            "p95_latency_ms": p95_latency_ms,
        }
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_transitions_are_edge_triggered() {
        let (st, f, al) = compute_next_state("unknown", 0, 2, true);
        assert_eq!((st.as_str(), f, al), ("up", 0, None));

        let (st, f, al) = compute_next_state("up", 0, 2, false);
        assert_eq!((st.as_str(), f, al), ("degraded", 1, None));

        let (st, f, al) = compute_next_state("degraded", 1, 2, false);
        assert_eq!((st.as_str(), f, al), ("down", 2, Some("monitor.down")));

        let (st, f, al) = compute_next_state("down", 2, 2, false);
        assert_eq!((st.as_str(), f, al), ("down", 3, None));

        let (st, f, al) = compute_next_state("down", 3, 2, true);
        assert_eq!((st.as_str(), f, al), ("up", 0, Some("monitor.recovered")));
    }

    #[test]
    fn stats_compute_uptime_avg_and_p95() {
        assert_eq!(compute_stats(&[]), (100.0, 0, 0));
        let sample = vec![
            (true, 10), (true, 20), (true, 30), (true, 40), (true, 50),
            (true, 60), (true, 70), (true, 80), (true, 90), (false, 200),
        ];
        let (uptime, avg, p95) = compute_stats(&sample);
        assert_eq!(uptime, 90.0);
        assert_eq!(avg, 65);
        assert_eq!(p95, 200);
    }

    #[tokio::test]
    async fn tcp_probe_succeeds_against_local_listener() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move {
            let _ = listener.accept().await;
        });
        let http = reqwest::Client::new();
        let out = probe_once(&http, "tcp", &addr.to_string(), "GET", 0, "", 3).await;
        assert!(out.ok, "err={}", out.error);
        let _ = accept.await;
    }
}
