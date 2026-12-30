use axum::{
    extract::{Path, State},
    routing::{delete, get, post, put},
    Json, Router,
};
use chrono::Utc;
use cron::Schedule;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{str::FromStr, sync::Arc, time::Duration};

use crate::{auth::Auth, crypto, db, error::{ApiResult, AppError}, state::AppState, workflow};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/workflows/yaml-to-json", post(yaml_to_json))
        .route("/api/workflows/json-to-yaml", post(json_to_yaml))
        .route("/api/workflows/yaml-to-jobs", post(yaml_to_jobs))
        .route("/api/workflows/jobs-to-yaml", post(jobs_to_yaml))
        .route("/api/scheduler/jobs", get(list_jobs).post(create_job))
        .route("/api/scheduler/jobs/{id}", put(update_job).delete(delete_job))
        .route("/api/scheduler/jobs/{id}/run", post(run_job_now))
        .route("/api/scheduler/runs", get(list_runs))
        .route("/api/scheduler/script-runs", post(run_script_now))
        .route("/api/trigger-tokens", get(list_tokens).post(create_token))
        .route("/api/trigger-tokens/{id}", delete(delete_token))
}

#[derive(Deserialize)]
struct YamlIn { yaml: String }
async fn yaml_to_json(Json(body): Json<YamlIn>) -> ApiResult<Json<Value>> {
    workflow::yaml_to_spec(&body.yaml).map(Json).map_err(AppError::bad)
}

async fn json_to_yaml(auth: Auth, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let _ = auth;
    workflow::spec_to_yaml(&body).map(|yaml| Json(json!({ "yaml": yaml }))).map_err(AppError::bad)
}

async fn yaml_to_jobs(Json(body): Json<YamlIn>) -> ApiResult<Json<Value>> {
    let jobs = workflow::yaml_to_workflow_jobs(&body.yaml).map_err(AppError::bad)?;
    let inputs = workflow::yaml_dispatch_inputs(&body.yaml);
    Ok(Json(json!({ "jobs": jobs, "inputs": inputs })))
}

async fn jobs_to_yaml(auth: Auth, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let _ = auth;
    let jobs: Vec<Value> = body.get("jobs").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("workflow");
    let inputs = workflow::validate_inputs(body.get("inputs").unwrap_or(&json!([]))).map_err(AppError::bad)?;
    workflow::jobs_to_yaml(name, &jobs, &inputs).map(|yaml| Json(json!({ "yaml": yaml }))).map_err(AppError::bad)
}

fn normalize_cron(expr: &str) -> Result<(Schedule, String), String> {
    let e = expr.trim();
    let parts: Vec<&str> = e.split_whitespace().collect();
    let full = match parts.len() {
        5 => format!("0 {e}"),
        6 | 7 => e.to_string(),
        _ => return Err("Cron 表达式需为 5 段（分 时 日 月 周）或 6 段（秒 分 时 日 月 周）".into()),
    };
    let sched = Schedule::from_str(&full).map_err(|err| format!("Cron 表达式无效: {err}"))?;
    Ok((sched, full))
}

fn fmt_utc(dt: chrono::DateTime<Utc>) -> String { dt.format("%Y-%m-%d %H:%M:%S%.3f").to_string() }

fn next_utc(expr: &str) -> Result<String, String> {
    let (s, _) = normalize_cron(expr)?;
    s.upcoming(Utc).next().map(fmt_utc).ok_or_else(|| "该 Cron 无可预见的执行时间".into())
}

fn upcoming_list(expr: &str) -> Vec<String> {
    match normalize_cron(expr) {
        Ok((s, _)) => s.upcoming(Utc).take(3).map(|d| d.with_timezone(&chrono::Local).format("%m-%d %H:%M:%S").to_string()).collect(),
        Err(_) => Vec::new(),
    }
}

async fn list_jobs(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT j.*, p.name AS pipeline_name FROM schedule_job j LEFT JOIN pipeline p ON p.id = j.pipeline_id WHERE j.tenant_id = $1 ORDER BY j.created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let mut out = Vec::new();
    for r in rows {
        let cron = db::col_str(&r, "cron_expr");
        out.push(json!({
            "id": db::col_str(&r, "id"), "name": db::col_str(&r, "name"), "job_type": db::col_str(&r, "job_type"),
            "pipeline_id": db::col_opt(&r, "pipeline_id"), "pipeline_name": db::col_opt(&r, "pipeline_name"),
            "branch": db::col_str(&r, "branch"), "script": db::col_str(&r, "script"),
            "params": serde_json::from_str::<Value>(&db::col_str(&r, "params_json")).unwrap_or(json!({})),
            "cron_expr": cron, "enabled": db::col_i64(&r, "enabled") != 0,
            "next_run_at": db::col_opt(&r, "next_run_at"), "last_run_at": db::col_opt(&r, "last_run_at"),
            "upcoming": upcoming_list(&cron)
        }));
    }
    Ok(Json(Value::Array(out)))
}

#[derive(Deserialize)]
struct JobReq {
    name: String, job_type: String, pipeline_id: Option<String>, branch: Option<String>,
    script: Option<String>, params: Option<Value>, cron_expr: String, enabled: Option<bool>,
}

async fn validate_job(s: &Arc<AppState>, tenant_id: &str, req: &JobReq) -> Result<String, AppError> {
    if req.name.trim().is_empty() { return Err(AppError::bad("任务名称不能为空")); }
    if !["pipeline", "script"].contains(&req.job_type.as_str()) { return Err(AppError::bad("job_type 仅支持 pipeline / script")); }
    let (normalized_next, _) = (next_utc(&req.cron_expr).map_err(AppError::bad)?, ());
    if req.job_type == "pipeline" {
        let pid = req.pipeline_id.clone().unwrap_or_default();
        if pid.is_empty() { return Err(AppError::bad("流水线任务必须选择流水线")); }
        let exists = sqlx::query("SELECT id FROM pipeline WHERE id = $1 AND tenant_id = $2").bind(&pid).bind(tenant_id).fetch_optional(&s.db).await?;
        if exists.is_none() { return Err(AppError::bad("所选流水线不存在")); }
    } else if req.script.as_deref().unwrap_or("").trim().is_empty() {
        return Err(AppError::bad("脚本任务必须填写 Shell 脚本内容"));
    }
    let _ = normalized_next;
    Ok(next_utc(&req.cron_expr).map_err(AppError::bad)?)
}

async fn create_job(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<JobReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let next_run = validate_job(&s, &auth.tenant_id, &req).await?;
    let id = db::new_id();
    sqlx::query("INSERT INTO schedule_job (id, tenant_id, name, job_type, pipeline_id, branch, script, params_json, cron_expr, enabled, next_run_at, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.name).bind(&req.job_type).bind(&req.pipeline_id).bind(req.branch.clone().unwrap_or_default())
        .bind(req.script.clone().unwrap_or_default()).bind(req.params.clone().unwrap_or(json!({})).to_string()).bind(&req.cron_expr)
        .bind(if req.enabled.unwrap_or(true) { 1 } else { 0 }).bind(&next_run).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "schedule.create", "schedule_job", &id, "ok", &format!("{} cron={}", req.name, req.cron_expr)).await;
    Ok(Json(json!({ "id": id, "next_run_at": next_run })))
}

async fn update_job(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<JobReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let next_run = validate_job(&s, &auth.tenant_id, &req).await?;
    sqlx::query("UPDATE schedule_job SET name = $1, job_type = $2, pipeline_id = $3, branch = $4, script = $5, params_json = $6, cron_expr = $7, enabled = $8, next_run_at = $9 WHERE id = $10 AND tenant_id = $11")
        .bind(&req.name).bind(&req.job_type).bind(&req.pipeline_id).bind(req.branch.unwrap_or_default()).bind(req.script.unwrap_or_default())
        .bind(req.params.unwrap_or(json!({})).to_string()).bind(&req.cron_expr).bind(if req.enabled.unwrap_or(true) { 1 } else { 0 })
        .bind(&next_run).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true, "next_run_at": next_run })))
}

async fn delete_job(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    sqlx::query("DELETE FROM schedule_job WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn execute_script_async(state: Arc<AppState>, run_id: String, tenant_id: String, command: String) {
    let res = tokio::time::timeout(Duration::from_secs(120), tokio::process::Command::new(crate::shell::bash()).arg("-lc").arg(&command).output()).await;
    let (status, log) = match res {
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            let err = String::from_utf8_lossy(&out.stderr);
            if !err.is_empty() { text.push_str("\n[stderr]\n"); text.push_str(&err); }
            if text.len() > 20000 { text = text[text.len() - 20000..].to_string(); }
            let st = if out.status.success() { "succeeded" } else { "failed" };
            (st.to_string(), format!("{text}\n[exit code: {}]", out.status.code().unwrap_or(-1)))
        }
        Ok(Err(e)) => ("failed".to_string(), format!("脚本启动失败: {e}")),
        Err(_) => ("failed".to_string(), "脚本执行超过 120 秒被终止".to_string()),
    };
    let r = sqlx::query("UPDATE job_run SET status = $1, log = $2, finished_at = $3 WHERE id = $4")
        .bind(&status).bind(&log).bind(db::now_ts()).bind(&run_id).execute(&state.db).await;
    if let Err(e) = r { tracing::warn!("job_run update failed: {e}"); }
    db::audit(&state.db, &tenant_id, "system", "scheduler.script.finish", "job_run", &run_id, if status == "succeeded" { "ok" } else { "failed" }, "").await;
}

async fn fire_job(state: &Arc<AppState>, job: &sqlx::postgres::PgRow, trigger_by: &str) -> Result<String, String> {
    let job_id = db::col_str(job, "id");
    let tenant_id = db::col_str(job, "tenant_id");
    let job_name = db::col_str(job, "name");
    let jtype = db::col_str(job, "job_type");
    let now = db::now_ts();
    sqlx::query("UPDATE schedule_job SET last_run_at = $1 WHERE id = $2").bind(&now).bind(&job_id).execute(&state.db).await.ok();

    if jtype == "pipeline" {
        let pl_id = db::col_opt(job, "pipeline_id").unwrap_or_default();
        let pl = sqlx::query("SELECT p.*, pr.default_branch, pr.name AS project_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
            .bind(&pl_id).bind(&tenant_id).fetch_optional(&state.db).await.map_err(|e| e.to_string())?.ok_or("流水线不存在或已删除")?;
        let params: Value = serde_json::from_str(&db::col_str(job, "params_json")).unwrap_or(json!({}));
        let jb = db::col_str(job, "branch");
        let branch_opt = if jb.is_empty() { None } else { Some(jb.as_str()) };
        let branch_display = if jb.is_empty() { db::col_str(&pl, "default_branch") } else { jb.clone() };
        let actor = format!("{trigger_by}({job_name})");
        let (run_id, _build_ids) = crate::routes::trigger_pipeline_run(
            state, &tenant_id, &pl, branch_opt, "", &actor, &params, false,
        ).await.map_err(|e| e.msg)?;
        sqlx::query("INSERT INTO job_run (id, tenant_id, job_id, job_type, job_name, ref_id, trigger_by, status, command, log, started_at) VALUES ($1, $2, $3, 'pipeline', $4, $5, $6, 'running', $7, $8, $9)")
            .bind(db::new_id()).bind(&tenant_id).bind(&job_id).bind(&job_name).bind(&run_id).bind(trigger_by)
            .bind(format!("触发工作流: {} (分支 {})", db::col_str(&pl, "name"), branch_display))
            .bind(format!("已下发工作流运行 {}", &run_id[..run_id.len().min(8)])).bind(&now).execute(&state.db).await.ok();
        Ok(run_id)
    } else {
        let command = db::col_str(job, "script");
        let run_id = db::new_id();
        sqlx::query("INSERT INTO job_run (id, tenant_id, job_id, job_type, job_name, ref_id, trigger_by, status, command, log, started_at) VALUES ($1, $2, $3, 'script', $4, NULL, $5, 'running', $6, '', $7)")
            .bind(&run_id).bind(&tenant_id).bind(&job_id).bind(&job_name).bind(trigger_by).bind(&command).bind(&now)
            .execute(&state.db).await.map_err(|e| e.to_string())?;
        tokio::spawn(execute_script_async(state.clone(), run_id.clone(), tenant_id, command));
        Ok(run_id)
    }
}

async fn run_job_now(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let job = sqlx::query("SELECT * FROM schedule_job WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("任务不存在"))?;
    let ref_id = fire_job(&s, &job, &format!("manual:{}", auth.username)).await.map_err(AppError::bad)?;
    Ok(Json(json!({ "ok": true, "ref_id": ref_id })))
}

#[derive(Deserialize)]
struct ScriptRunReq { command: String, name: Option<String> }
async fn run_script_now(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ScriptRunReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    if req.command.trim().is_empty() { return Err(AppError::bad("脚本内容不能为空")); }
    let run_id = db::new_id();
    sqlx::query("INSERT INTO job_run (id, tenant_id, job_id, job_type, job_name, ref_id, trigger_by, status, command, log, started_at) VALUES ($1, $2, '', 'script', $3, NULL, $4, 'running', $5, '', $6)")
        .bind(&run_id).bind(&auth.tenant_id).bind(req.name.unwrap_or_else(|| "手动脚本执行".into())).bind(&auth.actor()).bind(&req.command).bind(db::now_ts())
        .execute(&s.db).await?;
    tokio::spawn(execute_script_async(s.clone(), run_id.clone(), auth.tenant_id.clone(), req.command));
    Ok(Json(json!({ "run_id": run_id })))
}

async fn list_runs(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query(
        "SELECT r.id, r.job_id, r.job_type, r.job_name, r.ref_id, r.trigger_by,
                COALESCE(wr.status, b.status, r.status) AS status,
                CASE WHEN wr.id IS NOT NULL THEN 1::BIGINT ELSE 0::BIGINT END AS is_workflow_run,
                r.command, r.log, r.started_at, r.finished_at
         FROM job_run r
         LEFT JOIN workflow_run wr ON r.job_type = 'pipeline' AND wr.id = r.ref_id
         LEFT JOIN build b ON r.job_type = 'pipeline' AND b.id = r.ref_id
         WHERE r.tenant_id = $1 ORDER BY r.started_at DESC LIMIT 80"
    ).bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "job_id": db::col_str(r, "job_id"), "job_type": db::col_str(r, "job_type"),
        "job_name": db::col_str(r, "job_name"), "ref_id": db::col_opt(r, "ref_id"), "trigger_by": db::col_str(r, "trigger_by"),
        "status": db::col_str(r, "status"), "is_workflow_run": db::col_i64(r, "is_workflow_run") != 0,
        "command": db::col_str(r, "command"), "log": db::col_str(r, "log"),
        "started_at": db::col_str(r, "started_at"), "finished_at": db::col_opt(r, "finished_at")
    })).collect())))
}

// ───────────── 外部脚本触发令牌（SHA-256 哈希存储，仅放行触发类操作） ─────────────

async fn list_tokens(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT id, name, hint, created_at FROM trigger_token WHERE tenant_id = $1 ORDER BY created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "hint": db::col_str(r, "hint"), "created_at": db::col_str(r, "created_at")
    })).collect())))
}

#[derive(Deserialize)]
struct TokenReq { name: String }
async fn create_token(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<TokenReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let mut b = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut b);
    let raw = format!("kftrig_{}", hex::encode(b));
    let hash = crypto::sha256_hex(raw.as_bytes());
    let hint = format!("{}…{}", &raw[..10], &raw[raw.len() - 4..]);
    let id = db::new_id();
    sqlx::query("INSERT INTO trigger_token (id, tenant_id, name, token_hash, hint, created_at) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(&id).bind(&auth.tenant_id).bind(req.name.trim()).bind(hash).bind(&hint).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "token.create", "trigger_token", &id, "ok", &req.name).await;
    // 明文只在此处返回一次
    Ok(Json(json!({ "id": id, "token": raw, "hint": hint })))
}

async fn delete_token(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("DELETE FROM trigger_token WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "token.revoke", "trigger_token", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn load_script_token(state: &Arc<AppState>, raw_token: &str) -> Option<Auth> {
    if !raw_token.starts_with("kftrig_") { return None; }
    let hash = crypto::sha256_hex(raw_token.as_bytes());
    let row = sqlx::query("SELECT tenant_id, id FROM trigger_token WHERE token_hash = $1")
        .bind(&hash).fetch_optional(&state.db).await.ok().flatten()?;
    Some(Auth {
        user_id: "script-token".into(),
        username: format!("script:{}", &db::col_str(&row, "id")[..8.min(db::col_str(&row, "id").len())]),
        tenant_id: db::col_str(&row, "tenant_id"), role: "member".into(), token: raw_token.to_string(), is_script_token: true,
    })
}

pub fn script_token_allows(method: &str, path: &str) -> bool {
    if method == "GET" || method == "HEAD" {
        return path.starts_with("/api/builds") || path.starts_with("/api/pipelines");
    }
    if method == "POST" {
        return path.ends_with("/run") || path.ends_with("/cancel") || path.ends_with("/retry") || path == "/api/test-runs";
    }
    false
}

/// 后台 Cron 调度主循环（每 15 秒检查一次到期任务；每小时自动执行一次构建/制品保留清理）
pub async fn run_scheduler_loop(state: Arc<AppState>) {
    let mut interval = tokio::time::interval(Duration::from_secs(15));
    // 启动 5 分钟后首次执行清理，之后每小时一次
    let mut last_cleanup = std::time::Instant::now() - Duration::from_secs(3300);
    loop {
        interval.tick().await;
        let mon_state = state.clone();
        tokio::spawn(async move { crate::monitor::run_due_monitors(&mon_state).await; });
        if last_cleanup.elapsed() >= Duration::from_secs(3600) {
            last_cleanup = std::time::Instant::now();
            let cleanup_state = state.clone();
            tokio::spawn(async move { crate::retention::run_scheduled_cleanup(&cleanup_state).await; });
        }
        let rows = match sqlx::query("SELECT * FROM schedule_job WHERE enabled = 1").fetch_all(&state.db).await {
            Ok(r) => r,
            Err(e) => { tracing::warn!("scheduler query failed: {e}"); continue; }
        };
        let now = db::now_ts();
        for row in rows {
            let next_run = db::col_str(&row, "next_run_at");
            let cron = db::col_str(&row, "cron_expr");
            if next_run.is_empty() {
                if let Ok(nr) = next_utc(&cron) {
                    let _ = sqlx::query("UPDATE schedule_job SET next_run_at = $1 WHERE id = $2").bind(nr).bind(db::col_str(&row, "id")).execute(&state.db).await;
                }
                continue;
            }
            if next_run.as_str() <= now.as_str() {
                // 先推进 next_run_at 防重复触发
                let nr = next_utc(&cron).unwrap_or_else(|_| "9999-12-31 23:59:59.000".into());
                let r = sqlx::query("UPDATE schedule_job SET next_run_at = $1 WHERE id = $2 AND next_run_at = $3")
                    .bind(&nr).bind(db::col_str(&row, "id")).bind(&next_run).execute(&state.db).await;
                if let Ok(done) = r {
                    if done.rows_affected() == 1 {
                        if let Err(e) = fire_job(&state, &row, "cron").await {
                            tracing::warn!("cron job {} fire failed: {e}", db::col_str(&row, "name"));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cron_normalization_and_next_time() {
        let n = next_utc("*/5 * * * *").unwrap();
        assert!(n > db::now_ts(), "next run must be in the future: {n} vs {}", db::now_ts());
        assert!(next_utc("bad cron").is_err());
        assert!(next_utc("0 2 * * *").is_ok());
        assert!(next_utc("0 */2 * * * *").is_ok());
    }

    #[test]
    fn script_token_permission_scope() {
        assert!(script_token_allows("POST", "/api/pipelines/abc/run"));
        assert!(script_token_allows("POST", "/api/builds/abc/retry"));
        assert!(script_token_allows("GET", "/api/builds"));
        assert!(!script_token_allows("POST", "/api/projects"));
        assert!(!script_token_allows("POST", "/api/credentials"));
        assert!(!script_token_allows("DELETE", "/api/pipelines/abc"));
        assert!(!script_token_allows("GET", "/api/members"));
    }
}
