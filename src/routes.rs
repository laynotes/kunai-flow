use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{sse::{Event, KeepAlive, Sse}, IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use futures::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

use crate::{auth::Auth, crypto, db, engine::{self, Step}, error::{ApiResult, AppError}, state::AppState};

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/webhooks/git/{project_id}", post(webhook_git))
        // auth & tenant
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/me", get(me))
        .route("/api/auth/change-password", post(change_password))
        .route("/api/auth/switch-tenant", post(switch_tenant))
        .route("/api/tenants", get(list_tenants).post(create_tenant))
        .route("/api/members", get(list_members).post(add_member))
        .route("/api/members/{user_id}", put(update_member).delete(remove_member))
        // projects & pipelines
        .route("/api/projects", get(list_projects).post(create_project))
        .route("/api/projects/{id}", put(update_project).delete(delete_project))
        .route("/api/projects/{id}/webhook", get(get_project_webhook))
        .route("/api/projects/{id}/branches", get(project_branches))
        .route("/api/git/branches", post(git_remote_branches))
        .route("/api/projects/{id}/repo-workflows", get(repo_workflows))
        .route("/api/projects/{id}/sync-workflows", post(sync_project_workflows))
        .route("/api/servers", get(list_servers).post(create_server))
        .route("/api/servers/{id}", put(update_server).delete(delete_server))
        .route("/api/servers/{id}/test", post(test_server))
        .route("/api/servers/{id}/toolchains", get(server_toolchains))
        .route("/api/agents", get(crate::agent::list_agents))
        .route("/api/agents/enroll-token", post(crate::agent::create_enroll_token))
        .route("/api/agents/{id}", put(crate::agent::update_agent).delete(crate::agent::delete_agent))
        .route("/api/agents/{id}/probe", post(crate::agent::probe_agent))
        .route("/api/agents/{id}/toolchains", get(crate::agent::agent_toolchains))
        .route("/api/agent/register", post(crate::agent::register_agent))
        .route("/api/agent/ws", get(crate::agent::agent_ws))
        .route("/api/agent/tasks/{task_id}/source.tar.gz", get(crate::agent::download_task_source))
        .route("/api/agent/tasks/{task_id}/files", post(crate::agent::upload_task_files).layer(DefaultBodyLimit::max(512 * 1024 * 1024)))
        .route("/api/workflows/dry-run", post(workflow_dry_run))
        .route("/api/builds/{id}/approval", post(decide_step_approval))
        .route("/api/approvals/pending", get(pending_approvals))
        .route("/api/pipelines", get(list_pipelines).post(create_pipeline))
        .route("/api/pipelines/{id}", put(update_pipeline).delete(delete_pipeline))
        .route("/api/pipelines/{id}/run", post(run_pipeline))
        .route("/api/pipelines/{id}/workflow-yaml", get(pipeline_workflow_yaml))
        .route("/api/pipelines/{id}/inputs", get(pipeline_inputs))
        // builds
        .route("/api/builds", get(list_builds))
        .route("/api/runs", get(list_runs))
        .route("/api/runs/{id}", get(get_run))
        .route("/api/runs/{id}/cancel", post(cancel_run))
        .route("/api/builds/{id}", get(get_build))
        .route("/api/builds/{id}/logs/stream", get(stream_logs))
        .route("/api/builds/{id}/cancel", post(cancel_build))
        .route("/api/builds/{id}/retry", post(retry_build))
        .route("/api/builds/{id}/ai-diagnose", get(crate::ai::get_build_diagnosis).post(crate::ai::diagnose_build))
        .route("/api/retention/policy", get(crate::retention::get_policy).put(crate::retention::update_policy))
        .route("/api/retention/run", post(crate::retention::run_cleanup_now))
        .route("/api/artifacts", get(list_artifacts))
        .route("/api/artifacts/{id}/download", get(download_artifact))
        // tests
        .route("/api/test-cases", get(list_test_cases).post(create_test_case))
        .route("/api/test-cases/{id}", put(update_test_case).delete(delete_test_case))
        .route("/api/ai/generate-cases", post(ai_generate_cases))
        // ai settings, providers, local clis & workflow assistant
        .route("/api/ai/settings", get(crate::ai::get_settings).put(crate::ai::update_settings))
        .route("/api/ai/providers", post(crate::ai::create_provider))
        .route("/api/ai/providers/probe", post(crate::ai::probe_provider))
        .route("/api/ai/providers/{id}", put(crate::ai::update_provider).delete(crate::ai::delete_provider))
        .route("/api/ai/providers/{id}/duplicate", post(crate::ai::duplicate_provider))
        .route("/api/ai/local-clis", get(crate::ai::list_local_clis))
        .route("/api/ai/sessions", get(crate::ai::list_sessions).post(crate::ai::create_session))
        .route("/api/ai/sessions/{id}", get(crate::ai::get_session).put(crate::ai::update_session).delete(crate::ai::delete_session))
        .route("/api/ai/workflow/chat", post(crate::ai::workflow_chat))
        .route("/api/ai/workflow/preview", post(crate::ai::workflow_preview))
        .route("/api/test-runs", get(list_test_runs).post(create_test_run))
        .route("/api/test-runs/{id}", get(get_test_run))
        // environments & deployments
        .route("/api/environments", get(list_environments).post(create_environment))
        .route("/api/environments/{id}", put(update_environment).delete(delete_environment))
        .route("/api/deployments", get(list_deployments).post(create_deployment))
        .route("/api/deployments/{id}/approve", post(approve_deployment))
        .route("/api/deployments/{id}/rollback", post(rollback_deployment))
        // targets
        .route("/api/targets", get(list_targets))
        .route("/api/targets/check", post(check_target))
        .route("/api/toolchain-installs", post(add_toolchain_install))
        .route("/api/toolchain-installs/{id}", delete(delete_toolchain_install))
        .route("/api/toolchain-types", get(list_toolchain_types).post(create_toolchain_type))
        .route("/api/toolchain-types/{id}", delete(delete_toolchain_type))
        // credentials
        .route("/api/credentials", get(list_credentials).post(create_credential))
        .route("/api/credentials/{id}", delete(delete_credential))
        // alerts & smtp
        .route("/api/alert-rules", get(list_alert_rules).post(create_alert_rule))
        .route("/api/alert-rules/{id}", put(update_alert_rule).delete(delete_alert_rule))
        .route("/api/alert-rules/{id}/test", post(test_alert_rule))
        .route("/api/alert-deliveries", get(list_alert_deliveries))
        .route("/api/smtp/config", get(crate::notify::get_smtp_config).put(crate::notify::update_smtp_config))
        .route("/api/smtp/test", post(crate::notify::test_smtp_config))
        // synthetic monitors
        .route("/api/monitors", get(crate::monitor::list_monitors).post(crate::monitor::create_monitor))
        .route("/api/monitors/{id}", put(crate::monitor::update_monitor).delete(crate::monitor::delete_monitor))
        .route("/api/monitors/{id}/check", post(crate::monitor::check_monitor_now))
        .route("/api/monitors/{id}/history", get(crate::monitor::monitor_history))
        // audit
        .route("/api/audit", get(list_audit))
        .route("/api/audit/export", get(export_audit))
        // streamable HTTP MCP server & management
        .route(
            "/mcp",
            post(crate::mcp_server::handle_mcp_post)
                .get(crate::mcp_server::handle_mcp_get)
                .delete(crate::mcp_server::handle_mcp_delete)
                .options(crate::mcp_server::handle_mcp_options),
        )
        .route("/api/mcp-server/config", get(crate::mcp_server::get_config).put(crate::mcp_server::update_config))
        .route("/api/mcp-server/rotate-token", post(crate::mcp_server::rotate_token))
        .route("/api/mcp-server/sessions", get(crate::mcp_server::list_sessions))
        .route("/api/mcp-server/sessions/{sid}", delete(crate::mcp_server::kick_session))
        // unified AI / MCP call traces
        .route("/api/call-logs", get(crate::call_logs::list_call_logs).delete(crate::call_logs::clear_call_logs))
        .route("/api/call-logs/trace/{kind}/{trace_id}", get(crate::call_logs::get_trace_timeline))
        .route("/api/call-logs/policy", put(crate::call_logs::update_policy))
        // static SPA
        .merge(crate::scheduler::router())
        .fallback(spa_fallback)
        .with_state(state)
}

async fn healthz() -> Json<Value> { Json(json!({ "status": "ok" })) }

// ─────────────── 认证 / 租户 / 成员 ───────────────

#[derive(Deserialize)]
struct LoginReq { username: String, password: String, tenant_id: Option<String> }

async fn login(State(s): State<Arc<AppState>>, Json(req): Json<LoginReq>) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT id, username, password_hash, salt FROM app_user WHERE username = $1")
        .bind(&req.username).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::unauthorized("用户名或密码错误"))?;
    let stored = db::col_str(&row, "password_hash");
    let salt = db::col_str(&row, "salt");
    if !crypto::ct_eq(&crypto::hash_password(&req.password, &salt), &stored) {
        return Err(AppError::unauthorized("用户名或密码错误"));
    }
    let uid = db::col_str(&row, "id");
    let tid = req.tenant_id.unwrap_or_else(|| "default".into());
    let mem = sqlx::query("SELECT role FROM tenant_member WHERE user_id = $1 AND tenant_id = $2")
        .bind(&uid).bind(&tid).fetch_optional(&s.db).await?;
    let role = if let Some(m) = mem {
        db::col_str(&m, "role")
    } else {
        let first = sqlx::query("SELECT tenant_id, role FROM tenant_member WHERE user_id = $1 ORDER BY created_at LIMIT 1")
            .bind(&uid).fetch_optional(&s.db).await?;
        let Some(first) = first else { return Err(AppError::forbidden("账号未加入任何团队")); };
        let tid = db::col_str(&first, "tenant_id");
        let r = db::col_str(&first, "role");
        return Ok(Json(finish_login(&s, &uid, &req.username, &tid, &r).await?));
    };
    Ok(Json(finish_login(&s, &uid, &req.username, &tid, &role).await?))
}

async fn finish_login(s: &Arc<AppState>, uid: &str, username: &str, tid: &str, role: &str) -> Result<Value, AppError> {
    let token = crate::auth::issue_token(&s.db, uid, tid).await?;
    db::audit(&s.db, tid, &format!("user:{username}"), "auth.login", "user", uid, "ok", "").await;
    Ok(json!({ "token": token, "user": { "id": uid, "username": username, "tenant_id": tid, "role": role } }))
}

async fn logout(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    sqlx::query("DELETE FROM session WHERE token = $1").bind(&auth.token).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn me(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let trows = sqlx::query("SELECT t.id, t.name FROM tenant t JOIN tenant_member m ON m.tenant_id = t.id WHERE m.user_id = $1")
        .bind(&auth.user_id).fetch_all(&s.db).await?;
    let tenants: Vec<Value> = trows.iter().map(|r| json!({ "id": db::col_str(r, "id"), "name": db::col_str(r, "name") })).collect();
    Ok(Json(json!({
        "id": auth.user_id, "username": auth.username, "tenant_id": auth.tenant_id, "role": auth.role, "tenants": tenants
    })))
}

#[derive(Deserialize)]
struct ChangePwReq { old_password: String, new_password: String }
async fn change_password(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ChangePwReq>) -> ApiResult<Json<Value>> {
    if req.new_password.len() < 8 { return Err(AppError::bad("新密码长度至少 8 位")); }
    let row = sqlx::query("SELECT password_hash, salt FROM app_user WHERE id = $1").bind(&auth.user_id).fetch_one(&s.db).await?;
    if !crypto::ct_eq(&crypto::hash_password(&req.old_password, &db::col_str(&row, "salt")), &db::col_str(&row, "password_hash")) {
        return Err(AppError::bad("原密码不正确"));
    }
    let salt = hex::encode(rand::random::<[u8; 16]>());
    let h = crypto::hash_password(&req.new_password, &salt);
    sqlx::query("UPDATE app_user SET password_hash = $1, salt = $2 WHERE id = $3").bind(h).bind(salt).bind(&auth.user_id).execute(&s.db).await?;
    sqlx::query("DELETE FROM session WHERE user_id = $1 AND token != $2").bind(&auth.user_id).bind(&auth.token).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct SwitchTenantReq { tenant_id: String }
async fn switch_tenant(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<SwitchTenantReq>) -> ApiResult<Json<Value>> {
    let m = sqlx::query("SELECT role FROM tenant_member WHERE user_id = $1 AND tenant_id = $2")
        .bind(&auth.user_id).bind(&req.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::forbidden("不是该团队成员"))?;
    let role = db::col_str(&m, "role");
    let token = crate::auth::issue_token(&s.db, &auth.user_id, &req.tenant_id).await?;
    Ok(Json(json!({ "token": token, "user": { "id": auth.user_id, "username": auth.username, "tenant_id": req.tenant_id, "role": role } })))
}

async fn list_tenants(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT t.id, t.name, m.role FROM tenant t JOIN tenant_member m ON m.tenant_id = t.id WHERE m.user_id = $1")
        .bind(&auth.user_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({ "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "role": db::col_str(r, "role") })).collect())))
}

#[derive(Deserialize)]
struct CreateTenantReq { name: String }
async fn create_tenant(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<CreateTenantReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if req.name.trim().is_empty() { return Err(AppError::bad("租户名称不能为空")); }
    let tid = db::new_id();
    sqlx::query("INSERT INTO tenant (id, name, created_at) VALUES ($1, $2, $3)").bind(&tid).bind(req.name.trim()).bind(db::now_ts()).execute(&s.db).await?;
    sqlx::query("INSERT INTO tenant_member (id, tenant_id, user_id, role, created_at) VALUES ($1, $2, $3, 'admin', $4)")
        .bind(db::new_id()).bind(&tid).bind(&auth.user_id).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "tenant.create", "tenant", &tid, "ok", &req.name).await;
    Ok(Json(json!({ "id": tid })))
}

async fn list_members(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT u.id, u.username, m.role, m.created_at FROM tenant_member m JOIN app_user u ON u.id = m.user_id WHERE m.tenant_id = $1 ORDER BY m.created_at")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "username"), "username": db::col_str(r, "username"),
        "email": format!("{}@local", db::col_str(r, "username")), "role": db::col_str(r, "role"), "joined_at": db::col_str(r, "created_at"),
        "joinedAt": db::col_str(r, "created_at")
    })).collect())))
}

#[derive(Deserialize)]
struct AddMemberReq { username: String, password: Option<String>, role: String }
async fn add_member(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<AddMemberReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if !["admin", "member", "viewer"].contains(&req.role.as_str()) { return Err(AppError::bad("非法角色")); }
    let username = req.username.trim().to_string();
    if username.is_empty() { return Err(AppError::bad("用户名不能为空")); }
    let existing = sqlx::query("SELECT id FROM app_user WHERE username = $1").bind(&username).fetch_optional(&s.db).await?;
    let uid = if let Some(u) = existing {
        db::col_str(&u, "id")
    } else {
        let pw = req.password.clone().unwrap_or_else(|| "KunFlow@2026".into());
        if pw.len() < 8 { return Err(AppError::bad("初始密码至少 8 位")); }
        let salt = hex::encode(rand::random::<[u8; 16]>());
        let h = crypto::hash_password(&pw, &salt);
        let id = db::new_id();
        sqlx::query("INSERT INTO app_user (id, username, password_hash, salt, created_at) VALUES ($1, $2, $3, $4, $5)")
            .bind(&id).bind(&username).bind(h).bind(salt).bind(db::now_ts()).execute(&s.db).await?;
        id
    };
    let exists_mem = sqlx::query("SELECT id FROM tenant_member WHERE user_id = $1 AND tenant_id = $2").bind(&uid).bind(&auth.tenant_id).fetch_optional(&s.db).await?;
    if exists_mem.is_some() { return Err(AppError::bad("该用户已是团队成员")); }
    sqlx::query("INSERT INTO tenant_member (id, tenant_id, user_id, role, created_at) VALUES ($1, $2, $3, $4, $5)")
        .bind(db::new_id()).bind(&auth.tenant_id).bind(&uid).bind(&req.role).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "member.add", "user", &uid, "ok", &format!("username={username} role={}", req.role)).await;
    Ok(Json(json!({ "id": uid })))
}

#[derive(Deserialize)]
struct UpdateMemberReq { role: String }
async fn update_member(State(s): State<Arc<AppState>>, auth: Auth, Path(user_id): Path<String>, Json(req): Json<UpdateMemberReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if user_id == auth.user_id { return Err(AppError::bad("不能修改自己的角色（避免误操作锁死）")); }
    if !["admin", "member", "viewer"].contains(&req.role.as_str()) { return Err(AppError::bad("非法角色")); }
    sqlx::query("UPDATE tenant_member SET role = $1 WHERE user_id = $2 AND tenant_id = $3")
        .bind(&req.role).bind(&user_id).bind(&auth.tenant_id).execute(&s.db).await?;
    sqlx::query("DELETE FROM session WHERE user_id = $1 AND tenant_id = $2").bind(&user_id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "member.role", "user", &user_id, "ok", &req.role).await;
    Ok(Json(json!({ "ok": true })))
}

async fn remove_member(State(s): State<Arc<AppState>>, auth: Auth, Path(user_id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if user_id == auth.user_id { return Err(AppError::bad("不能移除自己")); }
    sqlx::query("DELETE FROM tenant_member WHERE user_id = $1 AND tenant_id = $2").bind(&user_id).bind(&auth.tenant_id).execute(&s.db).await?;
    sqlx::query("DELETE FROM session WHERE user_id = $1 AND tenant_id = $2").bind(&user_id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "member.remove", "user", &user_id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

// ─────────────── 项目 / 流水线 ───────────────

const PROJ_COLS: &[&str] = &["id", "tenant_id", "name", "repo_url", "local_dir", "default_branch", "created_at", "git_cred_id", "note", "checkout_mode"];

async fn list_projects(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT id, tenant_id, name, repo_url, local_dir, default_branch, created_at, git_cred_id, note, checkout_mode FROM project WHERE tenant_id = $1 ORDER BY created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(db::rows_json(&rows, PROJ_COLS)))
}

#[derive(Deserialize)]
struct ProjectReq {
    name: String, repo_url: Option<String>, local_dir: Option<String>, default_branch: Option<String>,
    git_token: Option<String>, git_credential_id: Option<String>, note: Option<String>,
    checkout_mode: Option<String>,
}

fn parse_project_checkout_mode(raw: Option<&str>) -> Result<Option<&'static str>, AppError> {
    match raw.map(str::trim).map(|s| s.to_ascii_lowercase()).as_deref() {
        None | Some("") => Ok(None),
        Some("server") => Ok(Some("server")),
        Some("node") => Ok(Some("node")),
        Some(_) => Err(AppError::bad("checkout_mode 仅支持 server 或 node")),
    }
}


async fn save_git_credential_if_any(s: &Arc<AppState>, tenant_id: &str, project_id: &str, req: &ProjectReq) -> ApiResult<String> {
    if let Some(t) = req.git_token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        if t.len() > 512 { return Err(AppError::bad("令牌过长")); }
        let ct = crypto::seal(&s.key, t).map_err(AppError::internal)?;
        let cid = db::new_id();
        sqlx::query("INSERT INTO credential (id, tenant_id, project_id, name, kind, ciphertext, updated_at) VALUES ($1, $2, $3, $4, 'git_token', $5, $6)")
            .bind(&cid).bind(tenant_id).bind(project_id).bind(format!("git-token-{}", req.name.trim())).bind(ct).bind(db::now_ts())
            .execute(&s.db).await?;
        return Ok(cid);
    }
    if let Some(cid) = req.git_credential_id.as_deref() { return Ok(cid.to_string()); }
    // 编辑时未传 token 则保留原项目的凭据
    let row = sqlx::query("SELECT git_cred_id FROM project WHERE id = $1 AND tenant_id = $2").bind(project_id).bind(tenant_id).fetch_optional(&s.db).await?;
    Ok(row.map(|r| db::col_str(&r, "git_cred_id")).unwrap_or_default())
}

async fn create_project(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ProjectReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    if req.name.trim().is_empty() { return Err(AppError::bad("项目名不能为空")); }
    let id = db::new_id();
    let secret = hex::encode(rand::random::<[u8; 16]>());
    let git_cred_id = save_git_credential_if_any(&s, &auth.tenant_id, &id, &req).await?;
    let note = req.note.as_deref().map(str::trim).unwrap_or("");
    let checkout_mode = parse_project_checkout_mode(req.checkout_mode.as_deref())?.unwrap_or("server");
    sqlx::query("INSERT INTO project (id, tenant_id, name, repo_url, local_dir, default_branch, webhook_secret, created_at, git_cred_id, note, checkout_mode) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)")
        .bind(&id).bind(&auth.tenant_id).bind(req.name.trim()).bind(req.repo_url.unwrap_or_default()).bind(req.local_dir.unwrap_or_default())
        .bind(req.default_branch.unwrap_or_else(|| "main".into())).bind(&secret).bind(db::now_ts()).bind(&git_cred_id).bind(note).bind(checkout_mode).execute(&s.db).await?;
    sqlx::query("INSERT INTO environment (id, tenant_id, project_id, name, env_type, config_json, created_at) VALUES ($1, $2, $3, 'test', 'test', '{}', $4)")
        .bind(db::new_id()).bind(&auth.tenant_id).bind(&id).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "project.create", "project", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id, "webhook_secret": secret, "webhook_path": format!("/webhooks/git/{id}") })))
}

async fn update_project(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<ProjectReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let git_cred_id = save_git_credential_if_any(&s, &auth.tenant_id, &id, &req).await?;
    let note = req.note.as_deref().map(str::trim);
    let checkout_mode = parse_project_checkout_mode(req.checkout_mode.as_deref())?;
    sqlx::query("UPDATE project SET name = $1, repo_url = $2, local_dir = $3, default_branch = $4, git_cred_id = $5, note = COALESCE($6, note), checkout_mode = COALESCE($7, checkout_mode) WHERE id = $8 AND tenant_id = $9")
        .bind(&req.name).bind(req.repo_url.unwrap_or_default()).bind(req.local_dir.unwrap_or_default())
        .bind(req.default_branch.unwrap_or_else(|| "main".into())).bind(&git_cred_id).bind(note).bind(checkout_mode).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "project.update", "project", &id, "ok", &req.name).await;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_project(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let prow = sqlx::query("SELECT name FROM project WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("项目不存在或不属于当前团队"))?;
    let pname = db::col_str(&prow, "name");
    let tid = &auth.tenant_id;
    let stmts = [
        "DELETE FROM approval_gate WHERE build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM artifact WHERE build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM build_log WHERE build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM test_result WHERE run_id IN (SELECT id FROM test_run WHERE tenant_id = $2 AND build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)) OR case_id IN (SELECT id FROM test_case WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM test_run WHERE tenant_id = $2 AND build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM test_case WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM job_run WHERE job_id IN (SELECT id FROM schedule_job WHERE tenant_id = $2 AND pipeline_id IN (SELECT id FROM pipeline WHERE project_id = $1 AND tenant_id = $2))",
        "DELETE FROM schedule_job WHERE tenant_id = $2 AND pipeline_id IN (SELECT id FROM pipeline WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM deployment WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM environment WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM credential WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM build WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM pipeline WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM project WHERE id = $1 AND tenant_id = $2",
    ];
    for sql in stmts {
        sqlx::query(sql).bind(&id).bind(tid).execute(&s.db).await.map_err(|e| AppError::internal(format!("清理项目关联数据失败: {e}")))?;
    }
    db::audit(&s.db, tid, &auth.actor(), "project.delete", "project", &id, "ok", &format!("删除项目 {pname} 及全部关联流水线/构建/环境/用例数据")).await;
    Ok(Json(json!({ "ok": true })))
}

async fn get_project_webhook(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT webhook_secret FROM project WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("项目不存在"))?;
    Ok(Json(json!({ "webhook_url": format!("/webhooks/git/{id}"), "webhook_secret": db::col_str(&row, "webhook_secret") })))
}

const PL_COLS: &[&str] = &["id", "tenant_id", "project_id", "name", "trigger_kind", "target_kind", "target_server", "steps_json", "toolchain_json", "env_json", "artifacts_json", "enabled", "created_at", "repo_workflow_path", "jobs_json", "inputs_json", "concurrency_mode", "concurrency_group"];

fn decode_pipeline(v: &Value) -> Value {
    let mut o = v.clone();
    if let Some(obj) = o.as_object_mut() {
        for (k, jk) in [("steps_json", "steps"), ("toolchain_json", "toolchain"), ("env_json", "env"), ("artifacts_json", "artifacts"), ("jobs_json", "jobs"), ("inputs_json", "inputs")] {
            let raw = obj.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            let parsed: Value = serde_json::from_str(&raw).unwrap_or(json!(null));
            obj.insert(jk.into(), parsed);
        }
        if let Some(b) = obj.get("enabled").and_then(|x| x.as_i64()) { obj.insert("enabled".into(), json!(b != 0)); }
        let name = obj.get("name").cloned().unwrap_or(Value::Null);
        obj.insert("pipeline_name".into(), name);
    }
    o
}

async fn list_pipelines(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT p.*, pr.name AS project_name FROM pipeline p LEFT JOIN project pr ON pr.id = p.project_id WHERE p.tenant_id = $1 ORDER BY p.created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let mut arr: Vec<Value> = rows.iter().map(|r| db::row_json(r, PL_COLS)).collect();
    for (i, r) in rows.iter().enumerate() {
        arr[i]["project_name"] = json!(db::col_str(r, "project_name"));
        arr[i] = decode_pipeline(&arr[i]);
    }
    Ok(Json(Value::Array(arr)))
}

#[derive(Deserialize)]
struct PipelineReq {
    name: String, project_id: String,
    trigger: Option<String>, trigger_kind: Option<String>,
    target: Option<String>, target_kind: Option<String>,
    server: Option<String>, target_server: Option<String>,
    steps: Value, toolchain: Option<Value>, env: Option<Value>, artifacts: Option<Value>,
    enabled: Option<bool>, repo_workflow_path: Option<String>, jobs: Option<Value>,
    inputs: Option<Value>, concurrency_mode: Option<String>, concurrency_group: Option<String>,
}

pub(crate) fn normalize_concurrency_mode(raw: Option<&str>) -> Result<String, AppError> {
    match raw.map(str::trim).unwrap_or("allow") {
        "" | "allow" => Ok("allow".to_string()),
        "cancel_previous" => Ok("cancel_previous".to_string()),
        "queue_exclusive" => Ok("queue_exclusive".to_string()),
        other => Err(AppError::bad(format!("不支持的并发模式: {other}（仅支持 allow / cancel_previous / queue_exclusive）"))),
    }
}

pub(crate) fn resolve_concurrency_key(pipeline_id: &str, group_tpl: &str, branch: &str) -> String {
    let tpl = group_tpl.trim();
    if tpl.is_empty() {
        format!("pl:{pipeline_id}:{branch}")
    } else {
        let expanded = tpl
            .replace("${{ branch }}", branch)
            .replace("${{branch}}", branch)
            .replace("${branch}", branch)
            .replace("${inputs.BRANCH}", branch);
        format!("grp:{expanded}")
    }
}

fn validate_pipeline(req: &PipelineReq) -> Result<Vec<Step>, AppError> {
    if req.name.trim().is_empty() { return Err(AppError::bad("流水线名称不能为空")); }
    let steps: Vec<Step> = serde_json::from_value(req.steps.clone()).map_err(|e| AppError::bad(format!("steps 格式错误: {e}")))?;
    if steps.is_empty() { return Err(AppError::bad("至少需要一个步骤")); }
    for s in &steps {
        match s.kind.as_str() {
            "shell" | "deploy" => if s.cmd.is_none() && s.action_id.is_none() { return Err(AppError::bad(format!("步骤 {} 缺少 cmd", s.name))); },
            "remote_action" => if s.action_id.is_none() { return Err(AppError::bad(format!("步骤 {} 缺少 action_id", s.name))); },
            "approval" => {}
            _ => {}
        }
    }
    Ok(steps)
}

async fn check_project_in_tenant(s: &Arc<AppState>, tenant_id: &str, project_id: &str) -> ApiResult<()> {
    let ok = sqlx::query("SELECT id FROM project WHERE id = $1 AND tenant_id = $2").bind(project_id).bind(tenant_id).fetch_optional(&s.db).await?.is_some();
    if ok { Ok(()) } else { Err(AppError::bad("项目不存在或不属于当前团队")) }
}

async fn create_pipeline(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<PipelineReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &req.project_id).await?;
    let steps = validate_pipeline(&req)?;
    if let Err(e) = crate::dag::validate_graph(&steps) { return Err(AppError::bad(e)); }
    let id = db::new_id();
    let trig = req.trigger_kind.clone().or(req.trigger.clone()).unwrap_or_else(|| "manual".into());
    let target = req.target_kind.clone().or(req.target.clone()).unwrap_or_else(|| "local".into());
    if !["local", "remote", "docker", "ssh", "agent"].contains(&target.as_str()) { return Err(AppError::bad("target 仅支持 local / remote / docker / ssh / agent")); }
    let inputs = crate::workflow::validate_inputs(req.inputs.as_ref().unwrap_or(&json!([]))).map_err(AppError::bad)?;
    let conc_mode = normalize_concurrency_mode(req.concurrency_mode.as_deref())?;
    let conc_group = req.concurrency_group.clone().unwrap_or_default().trim().chars().take(128).collect::<String>();
    let jobs_json = match &req.jobs {
        Some(Value::Array(a)) if !a.is_empty() => req.jobs.as_ref().unwrap().to_string(),
        _ => String::new(),
    };
    sqlx::query("INSERT INTO pipeline (id, tenant_id, project_id, name, trigger_kind, target_kind, target_server, steps_json, toolchain_json, env_json, artifacts_json, enabled, created_at, repo_workflow_path, jobs_json, inputs_json, concurrency_mode, concurrency_group) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.project_id).bind(&req.name).bind(&trig).bind(&target)
        .bind(&req.server.or(req.target_server).unwrap_or_default())
        .bind(req.steps.to_string()).bind(req.toolchain.clone().unwrap_or(json!({})).to_string())
        .bind(req.env.clone().unwrap_or(json!({})).to_string()).bind(req.artifacts.clone().unwrap_or(json!([])).to_string())
        .bind(if req.enabled.unwrap_or(true) { 1 } else { 0 }).bind(db::now_ts()).bind(req.repo_workflow_path.clone().unwrap_or_default())
        .bind(&jobs_json)
        .bind(json!(inputs).to_string())
        .bind(&conc_mode)
        .bind(&conc_group)
        .execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "pipeline.create", "pipeline", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id })))
}

async fn update_pipeline(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<PipelineReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let steps = validate_pipeline(&req)?;
    if let Err(e) = crate::dag::validate_graph(&steps) { return Err(AppError::bad(e)); }
    let inputs_norm = match &req.inputs { Some(v) => Some(crate::workflow::validate_inputs(v).map_err(AppError::bad)?), None => None };
    let conc_mode_opt = match &req.concurrency_mode { Some(m) => Some(normalize_concurrency_mode(Some(m))?), None => None };
    let conc_group_opt = req.concurrency_group.as_ref().map(|g| g.trim().chars().take(128).collect::<String>());
    let trig = req.trigger_kind.clone().or(req.trigger.clone()).unwrap_or_else(|| "manual".into());
    let target = req.target_kind.clone().or(req.target.clone()).unwrap_or_else(|| "local".into());
    let r = sqlx::query("UPDATE pipeline SET name = $1, trigger_kind = $2, target_kind = $3, target_server = $4, steps_json = $5, toolchain_json = $6, env_json = $7, artifacts_json = $8, enabled = $9, repo_workflow_path = $10 WHERE id = $11 AND tenant_id = $12")
        .bind(&req.name).bind(&trig).bind(&target).bind(&req.server.or(req.target_server).unwrap_or_default())
        .bind(req.steps.to_string()).bind(req.toolchain.clone().unwrap_or(json!({})).to_string())
        .bind(req.env.clone().unwrap_or(json!({})).to_string()).bind(req.artifacts.clone().unwrap_or(json!([])).to_string())
        .bind(if req.enabled.unwrap_or(true) { 1 } else { 0 }).bind(req.repo_workflow_path.clone().unwrap_or_default()).bind(&id).bind(&auth.tenant_id)
        .execute(&s.db).await?;
    if r.rows_affected() == 0 { return Err(AppError::not_found("流水线不存在")); }
    if let Some(cm) = conc_mode_opt {
        sqlx::query("UPDATE pipeline SET concurrency_mode = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(&cm).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    if let Some(cg) = conc_group_opt {
        sqlx::query("UPDATE pipeline SET concurrency_group = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(&cg).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    if let Some(jobs) = &req.jobs {
        let jobs_str = match jobs {
            Value::Array(a) if a.is_empty() => String::new(),
            other => other.to_string(),
        };
        sqlx::query("UPDATE pipeline SET jobs_json = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(jobs_str).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    if let Some(inputs) = inputs_norm {
        sqlx::query("UPDATE pipeline SET inputs_json = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(json!(inputs).to_string()).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "pipeline.update", "pipeline", &id, "ok", &req.name).await;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_pipeline(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    sqlx::query("DELETE FROM pipeline WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "pipeline.delete", "pipeline", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct RunReq { branch: Option<String>, commit_sha: Option<String>, params: Option<Value> }

pub(crate) async fn load_pipeline_yaml_for_tenant(s: &Arc<AppState>, tenant_id: &str, id: &str) -> ApiResult<Value> {
    let row = sqlx::query("SELECT p.project_id, p.repo_workflow_path, p.jobs_json, p.inputs_json, p.name, p.steps_json, p.toolchain_json, p.env_json, p.artifacts_json, p.target_kind, pr.default_branch FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
        .bind(id).bind(tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("流水线不存在"))?;
    let project_id = db::col_str(&row, "project_id");
    let repo_wf = db::col_str(&row, "repo_workflow_path");
    let branch = db::col_str(&row, "default_branch");
    let inputs = resolve_pipeline_inputs(s, tenant_id, &row, &branch).await;
    if !repo_wf.trim().is_empty() {
        let want = repo_wf.trim().trim_start_matches('/').split('#').next().unwrap_or("").to_string();
        let files = scan_project_workflow_files(s, tenant_id, &project_id, &branch).await?;
        if let Some((_, content)) = files.into_iter().find(|(p, _)| p == &want) {
            return Ok(json!({ "path": want, "content": content, "source": "repo", "project_id": project_id, "name": db::col_str(&row, "name"), "inputs": inputs }));
        }
    }
    // 回退：由当前 jobs_json 生成 YAML
    let mut jobs: Vec<Value> = serde_json::from_str(&db::col_str(&row, "jobs_json")).unwrap_or_default();
    if jobs.is_empty() {
        let steps: Value = serde_json::from_str(&db::col_str(&row, "steps_json")).unwrap_or(json!([]));
        jobs.push(json!({ "name": db::col_str(&row, "name"), "steps": steps, "toolchain": serde_json::from_str::<Value>(&db::col_str(&row, "toolchain_json")).unwrap_or(json!({})), "target": db::col_str(&row, "target_kind") }));
    }
    let stored_inputs: Vec<Value> = serde_json::from_str(&db::col_str(&row, "inputs_json")).unwrap_or_default();
    let yaml = crate::workflow::jobs_to_yaml(&db::col_str(&row, "name"), &jobs, &stored_inputs).map_err(AppError::bad)?;
    Ok(json!({ "path": repo_wf, "content": yaml, "source": "generated", "project_id": project_id, "name": db::col_str(&row, "name"), "inputs": inputs }))
}

async fn pipeline_workflow_yaml(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    Ok(Json(load_pipeline_yaml_for_tenant(&s, &auth.tenant_id, &id).await?))
}

/// 解析流水线的手动触发参数定义（画布保存的 inputs_json 优先 → 仓库 YAML 的 on.workflow_dispatch.inputs）
pub(crate) async fn resolve_pipeline_inputs(
    s: &Arc<AppState>, tenant_id: &str, row: &sqlx::postgres::PgRow, branch: &str,
) -> Vec<Value> {
    let stored: Vec<Value> = serde_json::from_str(&db::col_str(row, "inputs_json")).unwrap_or_default();
    if !stored.is_empty() { return stored; }
    let repo_wf = db::col_str(row, "repo_workflow_path");
    if repo_wf.trim().is_empty() { return stored; }
    let project_id = db::col_str(row, "project_id");
    let want = repo_wf.trim().trim_start_matches('/').split('#').next().unwrap_or("").to_string();
    if let Ok(files) = scan_project_workflow_files(s, tenant_id, &project_id, branch).await {
        if let Some((_, content)) = files.into_iter().find(|(p, _)| p == &want) {
            return crate::workflow::yaml_dispatch_inputs(&content);
        }
    }
    stored
}

/// 手动触发弹窗用：返回当前流水线的触发参数定义 + 全局环境变量（只读回显）
async fn pipeline_inputs(
    State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT p.*, pr.default_branch FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("流水线不存在"))?;
    let branch = q.get("branch").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        .unwrap_or_else(|| db::col_str(&row, "default_branch"));
    let inputs = resolve_pipeline_inputs(&s, &auth.tenant_id, &row, &branch).await;
    let env: Value = serde_json::from_str(&db::col_str(&row, "env_json")).unwrap_or(json!({}));
    Ok(Json(json!({ "inputs": inputs, "env": env })))
}

/// 解析流水线当前的工作流 job 定义（画布/编辑器保存的 jobs_json 优先 → 仓库 YAML → 画布单个隐式 job）
async fn resolve_pipeline_jobs(
    s: &Arc<AppState>, tenant_id: &str, row: &sqlx::postgres::PgRow, branch: &str,
) -> Result<Vec<crate::workflow::WorkflowJob>, AppError> {
    let project_id = db::col_str(row, "project_id");
    let repo_wf = db::col_str(row, "repo_workflow_path");
    let jobs_json = db::col_str(row, "jobs_json");
    let stored_jobs: Vec<crate::workflow::WorkflowJob> = if jobs_json.trim().is_empty() { vec![] } else { serde_json::from_str(&jobs_json).unwrap_or_default() };
    let jobs = if !stored_jobs.is_empty() {
        stored_jobs
    } else if !repo_wf.trim().is_empty() {
        let want = repo_wf.trim().trim_start_matches('/').to_string();
        let files = scan_project_workflow_files(s, tenant_id, &project_id, branch).await?;
        let content = files.into_iter().find(|(p, _)| p == &want).map(|(_, c)| c)
            .ok_or_else(|| AppError::bad(format!("仓库工作流文件不存在：{want}（分支 {branch}）")))?;
        crate::workflow::yaml_to_workflow_jobs(&content).map_err(AppError::bad)?
    } else {
        let steps: Value = serde_json::from_str(&db::col_str(row, "steps_json")).unwrap_or(json!([]));
        vec![crate::workflow::WorkflowJob {
            key: String::new(), job_key: String::new(), name: db::col_str(row, "name"),
            steps: steps.as_array().cloned().unwrap_or_default(),
            toolchain: serde_json::from_str(&db::col_str(row, "toolchain_json")).unwrap_or(json!({})),
            env: serde_json::from_str(&db::col_str(row, "env_json")).unwrap_or(json!({})),
            artifacts: serde_json::from_str(&db::col_str(row, "artifacts_json")).unwrap_or(json!([])),
            target: db::col_str(row, "target_kind"), server: db::col_str(row, "target_server"), needs: Vec::new(),
            checkout: None,
            checkout_mode: None,
        }]
    };
    Ok(jobs)
}

pub async fn trigger_pipeline_run(
    s: &Arc<AppState>,
    tenant_id: &str,
    row: &sqlx::postgres::PgRow,
    branch_opt: Option<&str>,
    commit_sha: &str,
    actor: &str,
    raw_params: &Value,
    strict_inputs: bool,
) -> Result<(String, Vec<String>), AppError> {
    let id = db::col_str(row, "id");
    let project_id = db::col_str(row, "project_id");
    let branch = branch_opt
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| db::col_str(row, "default_branch"));

    // 解析 job 定义：优先用平台保存的 jobs_json（同步/编辑器可改）；没有则读仓库 YAML；画布流水线 → 单个隐式 job
    let jobs = resolve_pipeline_jobs(s, tenant_id, row, &branch).await?;
    if jobs.is_empty() { return Err(AppError::bad("工作流没有定义任何 job")); }
    let trigger_inputs = resolve_pipeline_inputs(s, tenant_id, row, &branch).await;
    let params = if strict_inputs {
        crate::workflow::validate_dispatch_params(&trigger_inputs, raw_params).map_err(AppError::bad)?
    } else {
        crate::workflow::fill_dispatch_defaults(&trigger_inputs, raw_params)
    };

    let run_id = db::new_id();
    let now = db::now_ts();
    let inherited_tk = db::col_str(row, "target_kind");
    let inherited_ts = db::col_str(row, "target_server");
    let conc_mode = normalize_concurrency_mode(Some(&db::col_str(row, "concurrency_mode"))).unwrap_or_else(|_| "allow".into());
    let conc_group = db::col_str(row, "concurrency_group");
    let conc_key = resolve_concurrency_key(&id, &conc_group, &branch);

    if conc_mode == "cancel_previous" {
        let prior_runs = sqlx::query(
            "SELECT id FROM workflow_run
             WHERE tenant_id = $1 AND status IN ('queued','running','waiting_approval')
               AND (concurrency_key = $2 OR (concurrency_key = '' AND pipeline_id = $3 AND branch = $4))",
        )
        .bind(tenant_id).bind(&conc_key).bind(&id).bind(&branch)
        .fetch_all(&s.db).await.unwrap_or_default();
        for pr in prior_runs {
            let old_rid = db::col_str(&pr, "id");
            let brows = sqlx::query("SELECT id, status FROM build WHERE run_id = $1 AND tenant_id = $2")
                .bind(&old_rid).bind(tenant_id).fetch_all(&s.db).await.unwrap_or_default();
            let cancel_map = s.cancel.lock().await;
            for br in &brows {
                let bid = db::col_str(br, "id");
                let st = db::col_str(br, "status");
                if matches!(st.as_str(), "queued" | "waiting_approval") {
                    sqlx::query("UPDATE build SET status = 'canceled', finished_at = $1 WHERE id = $2 AND status IN ('queued','waiting_approval')")
                        .bind(&now).bind(&bid).execute(&s.db).await.ok();
                }
                if let Some(flag) = cancel_map.get(&bid) {
                    flag.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            drop(cancel_map);
            sqlx::query("UPDATE workflow_run SET status = 'canceled', finished_at = $1 WHERE id = $2 AND tenant_id = $3 AND status IN ('queued','running','waiting_approval')")
                .bind(&now).bind(&old_rid).bind(tenant_id).execute(&s.db).await.ok();
            s.run_sources.cleanup(&old_rid, &s.cfg.data_dir).await;
            db::audit(&s.db, tenant_id, actor, "run.concurrency_cancel", "workflow_run", &old_rid, "ok", &format!("superseded by {run_id} (key={conc_key})")).await;
        }
    }

    let initial_status = if conc_mode == "queue_exclusive" { "queued" } else { "running" };
    sqlx::query("INSERT INTO workflow_run (id, tenant_id, pipeline_id, project_id, branch, trigger_by, params_json, status, job_count, created_at, started_at, pipeline_name_snap, project_name_snap, concurrency_key, concurrency_mode) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)")
        .bind(&run_id).bind(tenant_id).bind(&id).bind(&project_id).bind(&branch).bind(actor)
        .bind(params.to_string()).bind(initial_status).bind(jobs.len() as i64).bind(&now).bind(&now)
        .bind(db::col_str(row, "name")).bind(db::col_str(row, "project_name"))
        .bind(&conc_key).bind(&conc_mode).execute(&s.db).await?;

    let mut build_ids: Vec<String> = Vec::new();
    for job in &jobs {
        let mut tk = if job.target.trim().is_empty() { inherited_tk.clone() } else { job.target.trim().to_lowercase() };
        if tk.is_empty() { tk = "local".into(); }
        let ts = if tk == "agent" {
            let sel = if !job.server.trim().is_empty() { job.server.trim().to_string() } else { inherited_ts.clone() };
            if sel.is_empty() { return Err(AppError::bad(format!("job「{}」target 为 agent 但未指定探针或标签", job.name))); }
            sel
        } else if !job.server.trim().is_empty() {
            let srow = sqlx::query("SELECT id FROM server WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
                .bind(tenant_id).bind(job.server.trim()).fetch_optional(&s.db).await?;
            db::col_str(&srow.ok_or_else(|| AppError::bad(format!("服务器「{}」不存在", job.server)))?, "id")
        } else if tk == "ssh" { inherited_ts.clone() } else { String::new() };
        if !["local", "docker", "ssh", "agent", "remote"].contains(&tk.as_str()) { return Err(AppError::bad(format!("不支持的 target: {tk}"))); }
        if tk == "ssh" && ts.is_empty() { return Err(AppError::bad(format!("job「{}」target 为 ssh 但未指定 server", job.name))); }
        let bid = engine::create_job_build(s, tenant_id, &id, &project_id, &branch, commit_sha, actor, &params, &run_id, job, &tk, &ts).await?;
        build_ids.push(bid);
    }
    engine::spawn_run_scheduler(s.clone(), run_id.clone());
    Ok((run_id, build_ids))
}

async fn run_pipeline(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, body: Option<Json<RunReq>>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT p.*, pr.default_branch, pr.name AS project_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("流水线不存在"))?;
    let req = body.map(|j| j.0).unwrap_or(RunReq { branch: None, commit_sha: None, params: None });
    let commit_sha = req.commit_sha.unwrap_or_default();
    let raw_params = req.params.unwrap_or(json!({}));
    let (run_id, build_ids) = trigger_pipeline_run(
        &s, &auth.tenant_id, &row, req.branch.as_deref(), &commit_sha, &auth.actor(), &raw_params, true,
    ).await?;
    Ok(Json(json!({ "run_id": run_id, "build_id": build_ids.first().cloned().unwrap_or_default(), "build_ids": build_ids })))
}


fn ls_remote_branch_names(txt: &str) -> Vec<String> {
    let mut branches: Vec<String> = txt.lines().filter_map(|l| l.split_once("refs/heads/").map(|(_, b)| b.trim().to_string()))
        .filter(|b| !b.is_empty()).collect();
    branches.sort(); branches.dedup();
    branches
}

fn branch_items_from_names(names: &[String], source: &str) -> Vec<Value> {
    names.iter().map(|n| json!({ "name": n, "source": source })).collect()
}

/// 本地仓库分支：refs/heads/* 标记为本机，refs/remotes/origin/* 标记为 origin 远端
fn local_repo_branch_items(txt: &str) -> Vec<Value> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in txt.lines() {
        let rn = line.trim();
        let (name, source) = if let Some(n) = rn.strip_prefix("refs/heads/") {
            (n, "local")
        } else if let Some(n) = rn.strip_prefix("refs/remotes/origin/") {
            if n == "HEAD" { continue; }
            (n, "remote")
        } else { continue; };
        if name.is_empty() || !seen.insert(format!("{source}:{name}")) { continue; }
        items.push(json!({ "name": name, "source": source }));
    }
    items
}

async fn project_branches(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT repo_url, local_dir, default_branch, git_cred_id FROM project WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("项目不存在"))?;
    let repo = db::col_str(&row, "repo_url");
    let local = db::col_str(&row, "local_dir");
    let has_repo = !repo.is_empty();
    let url = if has_repo { repo.clone() } else { local.clone() };
    let default_branch = db::col_str(&row, "default_branch");
    if url.is_empty() {
        return Ok(Json(json!({ "branches": [default_branch], "branch_items": [{ "name": default_branch, "source": "default" }], "default_branch": default_branch })));
    }
    if url.starts_with('-') || url.len() > 512 { return Err(AppError::bad("非法仓库地址")); }
    // 本地目录项目：直接读本地仓库的 refs/heads 与 refs/remotes/origin，区分「本机」与「origin/」分支
    if !has_repo && !local.is_empty() {
        let local_out = tokio::time::timeout(std::time::Duration::from_secs(10),
            tokio::process::Command::new("git").args(["-C", &local, "for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes/origin"]).stdin(std::process::Stdio::null()).output()).await;
        if let Ok(Ok(o)) = local_out {
            if o.status.success() {
                let items = local_repo_branch_items(&String::from_utf8_lossy(&o.stdout));
                if !items.is_empty() {
                    let mut branches: Vec<String> = items.iter().filter_map(|x| x["name"].as_str().map(String::from)).collect();
                    branches.sort(); branches.dedup();
                    return Ok(Json(json!({ "branches": branches, "branch_items": items, "default_branch": default_branch })));
                }
            }
        }
    }
    let state_arc = s.clone();
    let cred_id = db::col_str(&row, "git_cred_id");
    let mut askpass = None;
    let mut envs = crate::git_auth::plain_git_env();
    if let Some(tok) = crate::git_auth::decrypt_cred(&state_arc, &auth.tenant_id, &cred_id).await {
        if let Ok(ap) = crate::git_auth::make_askpass(&tok) { envs = ap.env.clone(); askpass = Some(ap); }
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(15),
        tokio::process::Command::new("git").args(["ls-remote", "--heads", "--", &url]).envs(&envs).stdin(std::process::Stdio::null()).output()).await;
    drop(askpass);
    match out {
        Ok(Ok(o)) if o.status.success() => {
            let txt = String::from_utf8_lossy(&o.stdout);
            let mut branches = ls_remote_branch_names(&txt);
            if branches.is_empty() { branches.push(default_branch.clone()); }
            let source = if has_repo { "remote" } else { "local" };
            let items = branch_items_from_names(&branches, source);
            Ok(Json(json!({ "branches": branches, "branch_items": items, "default_branch": default_branch })))
        }
        Ok(Ok(o)) => Ok(Json(json!({ "branches": [default_branch.clone()], "branch_items": [{ "name": default_branch, "source": "default" }], "default_branch": default_branch, "warning": crate::git_auth::friendly_git_error(&String::from_utf8_lossy(&o.stderr)) }))),
        _ => Ok(Json(json!({ "branches": [default_branch.clone()], "branch_items": [{ "name": default_branch, "source": "default" }], "default_branch": default_branch, "warning": "拉取远端分支超时，可手动输入分支名" })))
    }
}


#[derive(Deserialize)]
struct GitBranchesReq { repo_url: String, token: Option<String> }
async fn git_remote_branches(State(s): State<Arc<AppState>>, _auth: Auth, Json(req): Json<GitBranchesReq>) -> ApiResult<Json<Value>> {
    let _ = &s;
    let url = req.repo_url.trim().to_string();
    if url.is_empty() || url.starts_with('-') || url.len() > 512 { return Err(AppError::bad("请填写合法的仓库地址")); }
    let mut askpass = None;
    let mut envs = crate::git_auth::plain_git_env();
    if let Some(t) = req.token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        if t.len() > 512 { return Err(AppError::bad("令牌过长")); }
        let ap = crate::git_auth::make_askpass(t).map_err(AppError::bad)?;
        envs = ap.env.clone();
        askpass = Some(ap);
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(15),
        tokio::process::Command::new("git").args(["ls-remote", "--heads", "--", &url]).envs(&envs).stdin(std::process::Stdio::null()).output()).await;
    drop(askpass);
    match out {
        Ok(Ok(o)) if o.status.success() => {
            let txt = String::from_utf8_lossy(&o.stdout);
            let branches = ls_remote_branch_names(&txt);
            let items = branch_items_from_names(&branches, "remote");
            Ok(Json(json!({ "branches": branches, "branch_items": items, "count": branches.len() })))
        }
        Ok(Ok(o)) => Err(AppError::bad(crate::git_auth::friendly_git_error(&String::from_utf8_lossy(&o.stderr)))),
        _ => Err(AppError::bad("拉取远端分支超时（15 秒），请确认服务器能访问该仓库")),
    }
}

// ─────────────── Git Webhook（HMAC 校验） ───────────────

async fn webhook_git(State(s): State<Arc<AppState>>, Path(project_id): Path<String>, headers: HeaderMap, body: Bytes) -> ApiResult<Json<Value>> {
    let prow = sqlx::query("SELECT tenant_id, webhook_secret, default_branch FROM project WHERE id = $1").bind(&project_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("project not found"))?;
    let secret = db::col_str(&prow, "webhook_secret");
    let tenant_id = db::col_str(&prow, "tenant_id");
    let sig = headers.get("x-hub-signature-256").and_then(|v| v.to_str().ok());
    let gl_token = headers.get("x-gitlab-token").and_then(|v| v.to_str().ok());
    let valid = sig.map(|s| crypto::verify_github_signature(&secret, &body, Some(s))).unwrap_or(false)
        || gl_token.map(|t| crypto::ct_eq(t, &secret)).unwrap_or(false);
    if !valid {
        db::audit(&s.db, &tenant_id, &format!("webhook:{project_id}"), "webhook.trigger", "project", &project_id, "denied", "invalid signature").await;
        return Err(AppError::unauthorized("Webhook 签名校验失败"));
    }
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let branch = v.get("ref").and_then(|r| r.as_str()).map(|r| r.trim_start_matches("refs/heads/").to_string())
        .unwrap_or_else(|| db::col_str(&prow, "default_branch"));
    let sha = v.get("after").and_then(|c| c.as_str())
        .or_else(|| v.get("head_commit").and_then(|h| h.get("id")).and_then(|c| c.as_str())).unwrap_or("").to_string();
    let actor = format!("webhook:{project_id}");
    let rows = sqlx::query("SELECT p.*, pr.default_branch, pr.name AS project_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.project_id = $1 AND p.tenant_id = $2 AND p.enabled = 1 AND p.trigger_kind IN ('webhook', 'both')")
        .bind(&project_id).bind(&tenant_id).fetch_all(&s.db).await?;
    let mut run_ids = Vec::new();
    let mut ids = Vec::new();
    for r in &rows {
        match trigger_pipeline_run(&s, &tenant_id, r, Some(&branch), &sha, &actor, &json!({}), false).await {
            Ok((rid, bids)) => {
                run_ids.push(rid);
                ids.extend(bids);
            }
            Err(e) => {
                tracing::warn!("webhook trigger pipeline failed: {}", e.msg);
            }
        }
    }
    Ok(Json(json!({ "triggered": run_ids.len(), "run_ids": run_ids, "build_ids": ids })))
}

// ─────────────── 构建 / 日志 SSE / 重跑 / 制品 ───────────────

/// 按 needs 依赖算 job 所在层（0=入口，无依赖；上游缺失按 0 处理；有环保护）
fn run_job_layer(jobs: &[Value], key: &str, memo: &mut std::collections::HashMap<String, i64>, visiting: &mut Vec<String>) -> i64 {
    if let Some(v) = memo.get(key) { return *v; }
    if visiting.iter().any(|k| k == key) { return 0; }
    let needs: Vec<String> = jobs.iter().find(|j| j.get("job_key").and_then(|v| v.as_str()) == Some(key))
        .and_then(|j| j.get("needs"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    visiting.push(key.to_string());
    let mut max = -1i64;
    for n in &needs {
        if jobs.iter().any(|j| j.get("job_key").and_then(|v| v.as_str()) == Some(n.as_str())) {
            max = max.max(run_job_layer(jobs, n, memo, visiting));
        }
    }
    visiting.pop();
    let layer = if max < 0 { 0 } else { max + 1 };
    memo.insert(key.to_string(), layer);
    layer
}

pub(crate) async fn run_with_jobs(s: &Arc<AppState>, r: &sqlx::postgres::PgRow) -> Value {
    let id = db::col_str(r, "id");
    let jrows = sqlx::query("SELECT b.id, b.job_key, b.job_name, b.status, b.commit_sha, b.started_at, b.finished_at, b.steps_state, b.job_def_json, b.resolved_steps_json, COALESCE(p.steps_json, '') AS steps_json FROM build b LEFT JOIN pipeline p ON p.id = b.pipeline_id WHERE b.run_id = $1 ORDER BY b.started_at, b.job_key")
        .bind(&id).fetch_all(&s.db).await
        .unwrap_or_else(|e| { tracing::warn!("load run jobs failed: {e}"); Vec::new() });
    let mut jobs = Vec::new();
    let mut run_commit_sha = String::new();
    let (mut running, mut failed, mut canceled) = (false, false, false);
    for jr in &jrows {
        let st = db::col_str(jr, "status");
        let csha = db::col_str(jr, "commit_sha");
        if run_commit_sha.is_empty() && !csha.is_empty() { run_commit_sha = csha.clone(); }
        match st.as_str() { "queued" | "running" | "waiting_approval" => running = true, "failed" => failed = true, "canceled" => canceled = true, _ => {} }
        let steps_state: Value = serde_json::from_str(&db::col_str(jr, "steps_state")).unwrap_or(json!([]));
        // 链路图展开 job 内部步骤用：只带 name/kind，避免把完整步骤定义塞进轮询接口
        let job_def = serde_json::from_str::<Value>(&db::col_str(jr, "job_def_json")).ok();
        let resolved_raw = db::col_str(jr, "resolved_steps_json");
        let meta_full: Value = if !resolved_raw.is_empty() { serde_json::from_str(&resolved_raw).unwrap_or(json!([])) }
            else if let Some(steps) = job_def.as_ref().and_then(|v| v.get("steps").cloned()) { steps }
            else { serde_json::from_str(&db::col_str(jr, "steps_json")).unwrap_or(json!([])) };
        let steps_meta: Vec<Value> = meta_full.as_array().map(|a| a.iter().map(|m| json!({
            "name": m.get("name").cloned().unwrap_or(Value::Null), "kind": m.get("kind").cloned().unwrap_or(Value::Null)
        })).collect()).unwrap_or_default();
        jobs.push(json!({
            "id": db::col_str(jr, "id"), "job_key": db::col_str(jr, "job_key"), "job_name": db::col_str(jr, "job_name"),
            "status": st, "commit_sha": csha, "started_at": db::col_str(jr, "started_at"), "finished_at": db::col_str(jr, "finished_at"),
            "needs": serde_json::from_str::<Value>(&db::col_str(jr, "job_def_json")).ok().and_then(|v| v.get("needs").cloned()).unwrap_or(json!([])),
            "steps_state": steps_state, "steps_meta": steps_meta
        }));
    }
    // 按 needs 拓扑分层排序（入口 → 并行层 → 汇合），同层保持原顺序；与编排预览/画布一致，避免按创建顺序显示错乱
    let mut layers: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for j in &jobs {
        let k = j.get("job_key").and_then(|v| v.as_str()).unwrap_or("");
        let mut visiting = Vec::new();
        run_job_layer(&jobs, k, &mut layers, &mut visiting);
    }
    jobs.sort_by_key(|j| *layers.get(j.get("job_key").and_then(|v| v.as_str()).unwrap_or("")).unwrap_or(&0));
    let status = if running { "running" } else if failed { "failed" } else if canceled { "canceled" } else if jobs.is_empty() { "queued" } else { "succeeded" };
    let params: Value = serde_json::from_str(&db::col_str(r, "params_json")).unwrap_or(json!({}));
    json!({
        "id": id, "pipeline_id": db::col_str(r, "pipeline_id"), "pipeline_name": db::col_str(r, "pipeline_name_snap"),
        "project_id": db::col_str(r, "project_id"), "project_name": db::col_str(r, "project_name_snap"),
        "branch": db::col_str(r, "branch"), "commit_sha": run_commit_sha, "params": params,
        "status": status, "trigger_by": db::col_str(r, "trigger_by"),
        "created_at": db::col_str(r, "created_at"), "started_at": db::col_str(r, "started_at"), "finished_at": db::col_str(r, "finished_at"),
        "job_count": jobs.len(), "jobs": jobs
    })
}

async fn cancel_run(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("SELECT id FROM workflow_run WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("运行记录不存在"))?;
    let brows = sqlx::query("SELECT id, status FROM build WHERE run_id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let now = db::now_ts();
    let cancel_map = s.cancel.lock().await;
    for br in &brows {
        let bid = db::col_str(br, "id");
        let st = db::col_str(br, "status");
        if matches!(st.as_str(), "queued" | "waiting_approval") {
            sqlx::query("UPDATE build SET status = 'canceled', finished_at = $1 WHERE id = $2 AND status IN ('queued','waiting_approval')")
                .bind(&now).bind(&bid).execute(&s.db).await.ok();
        }
        if let Some(flag) = cancel_map.get(&bid) {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    drop(cancel_map);
    sqlx::query("UPDATE workflow_run SET status = 'canceled', finished_at = $1 WHERE id = $2 AND tenant_id = $3 AND status IN ('queued','running','waiting_approval')")
        .bind(&now).bind(&id).bind(&auth.tenant_id).execute(&s.db).await.ok();
    s.run_sources.cleanup(&id, &s.cfg.data_dir).await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "run.cancel", "workflow_run", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

async fn list_runs(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let project_id = q.get("project_id").cloned().unwrap_or_default();
    let limit: i64 = q.get("limit").and_then(|v| v.parse::<i64>().ok()).unwrap_or(50).clamp(1, 200);
    let rows = if project_id.is_empty() {
        sqlx::query("SELECT * FROM workflow_run WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT $2").bind(&auth.tenant_id).bind(limit).fetch_all(&s.db).await?
    } else {
        sqlx::query("SELECT * FROM workflow_run WHERE tenant_id = $1 AND project_id = $2 ORDER BY created_at DESC LIMIT $3").bind(&auth.tenant_id).bind(&project_id).bind(limit).fetch_all(&s.db).await?
    };
    let mut out = Vec::new();
    for r in &rows { out.push(run_with_jobs(&s, r).await); }
    Ok(Json(Value::Array(out)))
}

async fn get_run(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let r = sqlx::query("SELECT * FROM workflow_run WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("运行记录不存在"))?;
    Ok(Json(run_with_jobs(&s, &r).await))
}

const BLD_COLS: &[&str] = &["id", "pipeline_id", "project_id", "commit_sha", "branch", "status", "trigger_by", "workdir", "started_at", "finished_at"];

async fn list_builds(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let status = q.get("status").cloned().unwrap_or_default();
    // shortcut: 任务区统计一次最多读 5000 条构建，超过后需要服务端聚合接口
    let limit: i64 = q.get("limit").and_then(|v| v.parse::<i64>().ok()).unwrap_or(100).clamp(1, 5000);
    let rows = if status.is_empty() {
        sqlx::query("SELECT b.*, COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name, COALESCE(NULLIF(b.target_kind_snap, ''), p.target_kind, '') AS target_kind FROM build b LEFT JOIN pipeline p ON p.id = b.pipeline_id LEFT JOIN project pr ON pr.id = b.project_id WHERE b.tenant_id = $1 ORDER BY b.started_at DESC LIMIT $2")
            .bind(&auth.tenant_id).bind(limit).fetch_all(&s.db).await?
    } else {
        sqlx::query("SELECT b.*, COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name, COALESCE(NULLIF(b.target_kind_snap, ''), p.target_kind, '') AS target_kind FROM build b LEFT JOIN pipeline p ON p.id = b.pipeline_id LEFT JOIN project pr ON pr.id = b.project_id WHERE b.tenant_id = $1 AND b.status = $2 ORDER BY b.started_at DESC LIMIT $3")
            .bind(&auth.tenant_id).bind(&status).bind(limit).fetch_all(&s.db).await?
    };
    let mut arr: Vec<Value> = rows.iter().map(|r| db::row_json(r, BLD_COLS)).collect();
    for (i, r) in rows.iter().enumerate() {
        arr[i]["pipeline_name"] = json!(db::col_str(r, "pipeline_name"));
        arr[i]["project_name"] = json!(db::col_str(r, "project_name"));
        arr[i]["target_kind"] = json!(db::col_str(r, "target_kind"));
        arr[i]["job_name"] = json!(db::col_str(r, "job_name"));
        arr[i]["job_key"] = json!(db::col_str(r, "job_key"));
        arr[i]["run_id"] = json!(db::col_str(r, "run_id"));
    }
    Ok(Json(Value::Array(arr)))
}

async fn get_build(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT b.*, COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, p.steps_json, COALESCE(NULLIF(b.target_kind_snap, ''), p.target_kind, '') AS target_kind, p.target_server, COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name FROM build b LEFT JOIN pipeline p ON p.id = b.pipeline_id LEFT JOIN project pr ON pr.id = b.project_id WHERE b.id = $1 AND b.tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("构建不存在"))?;
    let mut b = db::row_json(&row, BLD_COLS);
    b["pipeline_name"] = json!(db::col_str(&row, "pipeline_name"));
    b["project_name"] = json!(db::col_str(&row, "project_name"));
    b["target_kind"] = json!(db::col_str(&row, "target_kind"));
    b["job_name"] = json!(db::col_str(&row, "job_name"));
    b["job_key"] = json!(db::col_str(&row, "job_key"));
    b["run_id"] = json!(db::col_str(&row, "run_id"));
    b["target_server"] = json!(db::col_str(&row, "target_server"));
    b["triggerBy"] = b.get("trigger_by").cloned().unwrap_or(Value::Null);
    b["startedAt"] = b.get("started_at").cloned().unwrap_or(Value::Null);
    b["finishedAt"] = b.get("finished_at").cloned().unwrap_or(Value::Null);
    b["steps_state"] = serde_json::from_str::<Value>(&db::col_str(&row, "steps_state")).unwrap_or(json!([]));
    let resolved_raw = db::col_str(&row, "resolved_steps_json");
    let job_steps = serde_json::from_str::<Value>(&db::col_str(&row, "job_def_json")).ok()
        .and_then(|v| v.get("steps").cloned());
    let meta_src = if !resolved_raw.is_empty() { resolved_raw }
        else if let Some(steps) = job_steps { steps.to_string() }
        else { db::col_str(&row, "steps_json") };
    let steps_meta: Value = serde_json::from_str(&meta_src).unwrap_or(json!([]));
    b["steps_meta"] = steps_meta;
    b["params"] = serde_json::from_str::<Value>(&db::col_str(&row, "params_json")).unwrap_or(json!({}));
    b["parent_build_id"] = json!(db::col_opt(&row, "parent_build_id"));

    let lrows = sqlx::query("SELECT seq, ts, stream, line, step_name FROM build_log WHERE build_id = $1 ORDER BY seq ASC LIMIT 5000").bind(&id).fetch_all(&s.db).await?;
    let logs: Vec<Value> = lrows.iter().map(|r| json!({ "seq": db::col_i64(r, "seq"), "ts": db::col_str(r, "ts"), "stream": db::col_str(r, "stream"), "line": db::col_str(r, "line"), "step_name": db::col_str(r, "step_name") })).collect();
    let arows = sqlx::query("SELECT id, name, size, sha256, storage, path FROM artifact WHERE build_id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let arts: Vec<Value> = arows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "size": db::col_i64(r, "size"),
        "size_text": format!("{} KiB", (db::col_i64(r, "size") + 1023) / 1024), "sha256": db::col_str(r, "sha256"), "storage": db::col_str(r, "storage"), "path": db::col_str(r, "path")
    })).collect();
    Ok(Json(json!({ "build": b, "logs": logs, "artifacts": arts })))
}

async fn stream_logs(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Sse<impl Stream<Item = Result<Event, std::convert::Infallible>>>> {
    let mut rx = s.log_tx.subscribe();
    let exists = sqlx::query("SELECT id FROM build WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?;
    if exists.is_none() { return Err(AppError::not_found("构建不存在")); }
    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&msg) {
                        if v.get("build_id").and_then(|b| b.as_str()) == Some(id.as_str()) {
                            yield Ok(Event::default().data(msg));
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    yield Ok(Event::default().data(json!({ "lagged": n }).to_string()));
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn cancel_build(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT status FROM build WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("构建不存在"))?;
    if db::col_str(&row, "status") == "queued" {
        sqlx::query("UPDATE build SET status = 'canceled', finished_at = $1 WHERE id = $2").bind(db::now_ts()).bind(&id).execute(&s.db).await?;
    }
    if let Some(f) = s.cancel.lock().await.get(&id) { f.store(true, std::sync::atomic::Ordering::Relaxed); }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "build.cancel", "build", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct RetryReq { from_failed: Option<bool> }

async fn retry_build(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, body: Option<Json<RetryReq>>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT * FROM build WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("构建不存在"))?;
    // job 构建（多 Job 链路里的单个任务）：像 GitHub Actions 一样只重跑该任务，新建单 job 的 run 聚合结果，不污染原 run
    if !db::col_str(&row, "run_id").is_empty() {
        let old_job_key = db::col_str(&row, "job_key");
        // 画布/工作流被编辑后重跑：按 job_key 重新解析当前最新任务定义（而不是沿用旧快照），改了步骤/目标服务器后立即生效
        let prow = sqlx::query("SELECT p.*, pr.default_branch, pr.name AS project_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
            .bind(db::col_str(&row, "pipeline_id")).bind(&auth.tenant_id).fetch_optional(&s.db).await?
            .ok_or_else(|| AppError::bad("所属流水线已不存在，无法重跑该任务"))?;
        let jobs = resolve_pipeline_jobs(&s, &auth.tenant_id, &prow, &db::col_str(&row, "branch")).await?;
        let job = jobs.iter().find(|j| j.key == old_job_key || (!j.job_key.is_empty() && j.job_key == old_job_key))
            .ok_or_else(|| AppError::bad(format!("当前工作流中已不存在任务「{}」（可能已改名或删除），请重新运行整个工作流", db::col_str(&row, "job_name"))))?;
        let inherited_tk = db::col_str(&prow, "target_kind");
        let inherited_ts = db::col_str(&prow, "target_server");
        let mut tk = if job.target.trim().is_empty() { inherited_tk.clone() } else { job.target.trim().to_lowercase() };
        if tk.is_empty() { tk = "local".into(); }
        let ts = if tk == "agent" {
            let sel = if !job.server.trim().is_empty() { job.server.trim().to_string() } else { inherited_ts.clone() };
            if sel.is_empty() { return Err(AppError::bad(format!("job「{}」target 为 agent 但未指定探针或标签", job.name))); }
            sel
        } else if !job.server.trim().is_empty() {
            let srow = sqlx::query("SELECT id FROM server WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
                .bind(&auth.tenant_id).bind(job.server.trim()).fetch_optional(&s.db).await?;
            db::col_str(&srow.ok_or_else(|| AppError::bad(format!("服务器「{}」不存在", job.server)))?, "id")
        } else if tk == "ssh" { inherited_ts.clone() } else { String::new() };
        if !["local", "docker", "ssh", "agent", "remote"].contains(&tk.as_str()) { return Err(AppError::bad(format!("不支持的 target: {tk}"))); }
        if tk == "ssh" && ts.is_empty() { return Err(AppError::bad(format!("job「{}」target 为 ssh 但未指定 server", job.name))); }
        let jd = json!({
            "steps": job.steps, "toolchain": job.toolchain, "env": job.env, "artifacts": job.artifacts,
            "target_kind": tk, "target_server": ts, "needs": [], "checkout": job.checkout,
            "checkout_mode": job.checkout_mode
        });
        let job_key = if job.key.is_empty() { old_job_key.clone() } else { job.key.clone() };
        let job_name = if job.name.trim().is_empty() { db::col_str(&row, "job_name") } else { job.name.clone() };
        let run_id = db::new_id();
        let now = db::now_ts();
        sqlx::query("INSERT INTO workflow_run (id, tenant_id, pipeline_id, project_id, branch, trigger_by, params_json, status, job_count, created_at, started_at, pipeline_name_snap, project_name_snap) VALUES ($1,$2,$3,$4,$5,$6,$7,'running',1,$8,$9,$10,$11)")
            .bind(&run_id).bind(&auth.tenant_id).bind(db::col_str(&row, "pipeline_id")).bind(db::col_str(&row, "project_id"))
            .bind(db::col_str(&row, "branch")).bind(&auth.actor()).bind(db::col_str(&row, "params_json"))
            .bind(&now).bind(&now).bind(db::col_str(&row, "pipeline_name_snap")).bind(db::col_str(&row, "project_name_snap"))
            .execute(&s.db).await?;
        let params: Value = serde_json::from_str(&db::col_str(&row, "params_json")).unwrap_or(json!({}));
        let bid = engine::create_build(&s, &auth.tenant_id, &db::col_str(&row, "pipeline_id"), &db::col_str(&row, "project_id"),
            &db::col_str(&row, "branch"), &db::col_str(&row, "commit_sha"), &auth.actor(), &params, Some(&id), None, 0).await?;
        sqlx::query("UPDATE build SET run_id = $1, job_key = $2, job_name = $3, job_def_json = $4, target_kind_snap = $5 WHERE id = $6")
            .bind(&run_id).bind(&job_key).bind(&job_name).bind(jd.to_string()).bind(&tk).bind(&bid).execute(&s.db).await?;
        db::audit(&s.db, &auth.tenant_id, &auth.actor(), "build.retry", "build", &bid, "ok", &format!("rerun job of {id} in run {run_id}")).await;
        engine::spawn_run_scheduler(s.clone(), run_id.clone());
        return Ok(Json(json!({ "build_id": bid, "run_id": run_id })));
    }
    let wd = db::col_str(&row, "workdir");
    let ws_ready = !wd.is_empty() && std::path::Path::new(&wd).is_dir() && std::fs::read_dir(&wd).map(|mut i| i.next().is_some()).unwrap_or(false);
    // 构建结束会清理工作区：若已清理则退化为全量重跑
    let from_failed = body.and_then(|b| b.from_failed).unwrap_or(false) && ws_ready;
    let (workdir_override, _) = if from_failed {
        let prev_states: Vec<engine::StepState> = serde_json::from_str(&db::col_str(&row, "steps_state")).unwrap_or_default();
        let prefix: Vec<engine::StepState> = prev_states.into_iter().take_while(|s| s.status == "succeeded").collect();
        let new_id = db::new_id();
        sqlx::query("INSERT INTO build (id, tenant_id, pipeline_id, project_id, commit_sha, branch, status, trigger_by, params_json, parent_build_id, workdir, steps_state, started_at) VALUES ($1, $2, $3, $4, $5, $6, 'queued', $7, $8, $9, $10, $11, $12)")
            .bind(&new_id).bind(&auth.tenant_id).bind(db::col_str(&row, "pipeline_id")).bind(db::col_str(&row, "project_id"))
            .bind(db::col_str(&row, "commit_sha")).bind(db::col_str(&row, "branch")).bind(&auth.actor()).bind(&db::col_str(&row, "params_json"))
            .bind(&id).bind(&wd).bind(serde_json::to_string(&prefix).unwrap_or_else(|_| "[]".into())).bind(db::now_ts()).execute(&s.db).await?;
        db::audit(&s.db, &auth.tenant_id, &auth.actor(), "build.retry", "build", &new_id, "ok", &format!("from_failed of {id}")).await;
        engine::spawn_build(s.clone(), new_id.clone());
        return Ok(Json(json!({ "build_id": new_id })));
    } else { (None, 0) };
    let params: Value = serde_json::from_str(&db::col_str(&row, "params_json")).unwrap_or(json!({}));
    let bid = engine::create_build(&s, &auth.tenant_id, &db::col_str(&row, "pipeline_id"), &db::col_str(&row, "project_id"),
        &db::col_str(&row, "branch"), &db::col_str(&row, "commit_sha"), &auth.actor(), &params, Some(&id), workdir_override, 0).await?;
    engine::spawn_build(s.clone(), bid.clone());
    Ok(Json(json!({ "build_id": bid })))
}

async fn list_artifacts(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let bid = q.get("build_id").cloned().unwrap_or_default();
    let rows = if bid.is_empty() {
        sqlx::query("SELECT * FROM artifact WHERE tenant_id = $1 ORDER BY build_id DESC LIMIT 100").bind(&auth.tenant_id).fetch_all(&s.db).await
    } else {
        sqlx::query("SELECT * FROM artifact WHERE tenant_id = $1 AND build_id = $2").bind(&auth.tenant_id).bind(&bid).fetch_all(&s.db).await
    }?;
    let list: Vec<Value> = rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "build_id": db::col_str(r, "build_id"), "name": db::col_str(r, "name"),
        "size": db::col_i64(r, "size"), "sha256": db::col_str(r, "sha256"), "storage": db::col_str(r, "storage"), "path": db::col_str(r, "path")
    })).collect();
    Ok(Json(Value::Array(list)))
}

async fn download_artifact(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Response> {
    let row = sqlx::query("SELECT name, path FROM artifact WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("制品不存在"))?;
    let path = db::col_str(&row, "path");
    let canon = std::fs::canonicalize(&path).map_err(|_| AppError::not_found("制品文件不存在或已被清理"))?;
    let root = std::fs::canonicalize(&s.cfg.data_dir).map_err(|_| AppError::internal("data_dir error"))?;
    if !canon.starts_with(&root) { return Err(AppError::forbidden("非法制品路径")); }
    let file = tokio::fs::File::open(&canon).await.map_err(|e| AppError::internal(e.to_string()))?;
    let stream = tokio_util::io::ReaderStream::new(file);
    let body = Body::from_stream(stream);
    let name = db::col_str(&row, "name").replace('"', "");
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))
        .body(body).unwrap())
}

// ─────────────── 测试用例 / AI 生成 / 测试执行 ───────────────

async fn list_test_cases(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let pid = q.get("project_id").cloned().unwrap_or_default();
    let rows = if pid.is_empty() {
        sqlx::query("SELECT * FROM test_case WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 500").bind(&auth.tenant_id).fetch_all(&s.db).await?
    } else {
        sqlx::query("SELECT * FROM test_case WHERE tenant_id = $1 AND project_id = $2 ORDER BY created_at DESC LIMIT 500").bind(&auth.tenant_id).bind(&pid).fetch_all(&s.db).await?
    };
    let list: Vec<Value> = rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "project_id": db::col_str(r, "project_id"), "suite": db::col_str(r, "suite_name"),
        "name": db::col_str(r, "name"), "kind": db::col_str(r, "kind"), "method": db::col_str(r, "method"),
        "path": db::col_str(r, "path"), "headers": serde_json::from_str::<Value>(&db::col_str(r, "headers_json")).unwrap_or(json!({})),
        "body": db::col_opt(r, "body"), "expected_status": db::col_i64(r, "expected_status"), "expected": format!("{} {}", db::col_i64(r, "expected_status"), db::col_opt(r, "expected_contains").unwrap_or_default()),
        "script": db::col_opt(r, "script"), "ai_generated": db::col_i64(r, "ai_generated") != 0, "created_at": db::col_str(r, "created_at")
    })).collect();
    Ok(Json(Value::Array(list)))
}

#[derive(Deserialize)]
struct TestCaseReq {
    project_id: String, suite_name: Option<String>, name: String, kind: Option<String>,
    method: Option<String>, path: String, headers: Option<Value>, body: Option<String>,
    expected_status: Option<i64>, expected_contains: Option<String>, script: Option<String>,
}

async fn create_test_case(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<TestCaseReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &req.project_id).await?;
    let id = db::new_id();
    let kind = req.kind.unwrap_or_else(|| "api".into());
    sqlx::query("INSERT INTO test_case (id, tenant_id, project_id, suite_name, name, kind, method, path, headers_json, body, expected_status, expected_contains, script, ai_generated, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 0, $14)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.project_id).bind(req.suite_name.unwrap_or_else(|| "Manual".into())).bind(&req.name)
        .bind(&kind).bind(req.method.unwrap_or_else(|| "GET".into())).bind(&req.path)
        .bind(req.headers.unwrap_or(json!({})).to_string()).bind(&req.body).bind(req.expected_status.unwrap_or(200))
        .bind(&req.expected_contains).bind(&req.script).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "test_case.create", "test_case", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id })))
}

async fn update_test_case(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<TestCaseReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("UPDATE test_case SET name = $1, method = $2, path = $3, headers_json = $4, body = $5, expected_status = $6, expected_contains = $7, script = $8 WHERE id = $9 AND tenant_id = $10")
        .bind(&req.name).bind(req.method.unwrap_or_else(|| "GET".into())).bind(&req.path).bind(req.headers.unwrap_or(json!({})).to_string())
        .bind(&req.body).bind(req.expected_status.unwrap_or(200)).bind(&req.expected_contains).bind(&req.script).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "test_case.update", "test_case", &id, "ok", &req.name).await;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_test_case(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("DELETE FROM test_case WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct AiGenReq { project_id: String, openapi: String, workdir: Option<String> }
async fn ai_generate_cases(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<AiGenReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &req.project_id).await?;
    let wd = req.workdir.unwrap_or_else(|| s.cfg.data_dir.display().to_string());
    let ids = engine::generate_cases_standalone(&s, &auth.tenant_id, &req.project_id, &req.openapi, &wd, None).await.map_err(AppError::bad)?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "ai.generate_cases", "project", &req.project_id, "ok", &format!("{} cases", ids.len())).await;
    Ok(Json(json!({ "case_ids": ids, "count": ids.len() })))
}

#[derive(Deserialize)]
struct TestRunReq { case_ids: Option<Vec<String>>, project_id: Option<String>, base_url: Option<String> }
async fn create_test_run(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<TestRunReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let mut ids = req.case_ids.unwrap_or_default();
    if ids.is_empty() {
        let rows = if let Some(pid) = &req.project_id {
            sqlx::query("SELECT id FROM test_case WHERE tenant_id = $1 AND project_id = $2 AND kind = 'api'").bind(&auth.tenant_id).bind(pid).fetch_all(&s.db).await?
        } else {
            sqlx::query("SELECT id FROM test_case WHERE tenant_id = $1 AND kind = 'api'").bind(&auth.tenant_id).fetch_all(&s.db).await?
        };
        ids = rows.iter().map(|r| db::col_str(r, "id")).collect();
    }
    let tenant_id = auth.tenant_id.clone();
    let base_url = req.base_url.unwrap_or_default();
    let state = s.clone();
    let run_id = engine::execute_test_cases(&state, &tenant_id, None, &ids, &base_url, &state.cfg.data_dir.display().to_string(), &BTreeMap::new(), &BTreeMap::new())
        .await.map_err(AppError::bad)?;
    Ok(Json(json!({ "run_id": run_id })))
}

async fn list_test_runs(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let runs = sqlx::query("SELECT * FROM test_run WHERE tenant_id = $1 ORDER BY started_at DESC LIMIT 50").bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let mut arr = Vec::new();
    for r in runs {
        let rid = db::col_str(&r, "id");
        let res = sqlx::query("SELECT * FROM test_result WHERE run_id = $1 AND tenant_id = $2 ORDER BY name").bind(&rid).bind(&auth.tenant_id).fetch_all(&s.db).await?;
        let results: Vec<Value> = res.iter().map(|x| json!({
            "id": db::col_str(x, "id"), "case_id": db::col_str(x, "case_id"), "name": db::col_str(x, "name"),
            "kind": db::col_str(x, "kind"), "status": db::col_str(x, "status"), "duration_ms": db::col_i64(x, "duration_ms"),
            "error": db::col_opt(x, "error"), "evidence_path": db::col_opt(x, "evidence_path"), "ai_generated": db::col_i64(x, "ai_generated") != 0
        })).collect();
        arr.push(json!({
            "id": rid, "build_id": db::col_opt(&r, "build_id"), "kind": db::col_str(&r, "kind"), "status": db::col_str(&r, "status"),
            "total": db::col_i64(&r, "total"), "passed": db::col_i64(&r, "passed"), "base_url": db::col_opt(&r, "base_url"),
            "started_at": db::col_str(&r, "started_at"), "results": results
        }));
    }
    Ok(Json(Value::Array(arr)))
}

async fn get_test_run(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let all = list_test_runs(State(s), auth).await?.0;
    Ok(Json(all.as_array().and_then(|a| a.iter().find(|x| x.get("id").and_then(|i| i.as_str()) == Some(id.as_str())).cloned()).unwrap_or(json!(null))))
}

// ─────────────── 环境 / 部署 / 审批 / 回滚 ───────────────


async fn delete_environment(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("DELETE FROM environment WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "environment.delete", "environment", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

async fn list_environments(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let pid = q.get("project_id").cloned().unwrap_or_default();
    let rows = if pid.is_empty() {
        sqlx::query("SELECT e.*, p.name AS project_name FROM environment e LEFT JOIN project p ON p.id = e.project_id WHERE e.tenant_id = $1").bind(&auth.tenant_id).fetch_all(&s.db).await?
    } else {
        sqlx::query("SELECT e.*, p.name AS project_name FROM environment e LEFT JOIN project p ON p.id = e.project_id WHERE e.tenant_id = $1 AND e.project_id = $2").bind(&auth.tenant_id).bind(&pid).fetch_all(&s.db).await?
    };
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "project_id": db::col_str(r, "project_id"), "project_name": db::col_str(r, "project_name"),
        "name": db::col_str(r, "name"), "env_type": db::col_str(r, "env_type"), "type": db::col_str(r, "env_type"),
        "config": serde_json::from_str::<Value>(&db::col_str(r, "config_json")).unwrap_or(json!({}))
    })).collect())))
}

#[derive(Deserialize)]
struct EnvReq { project_id: String, name: String, env_type: Option<String>, config: Option<Value> }
async fn create_environment(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<EnvReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &req.project_id).await?;
    let id = db::new_id();
    let et = req.env_type.unwrap_or_else(|| "test".into());
    if !["test", "staging", "prod"].contains(&et.as_str()) { return Err(AppError::bad("env_type 仅支持 test / staging / prod")); }
    sqlx::query("INSERT INTO environment (id, tenant_id, project_id, name, env_type, config_json, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.project_id).bind(&req.name).bind(&et)
        .bind(req.config.unwrap_or(json!({})).to_string()).bind(db::now_ts()).execute(&s.db).await?;
    Ok(Json(json!({ "id": id })))
}

async fn update_environment(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<EnvReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("UPDATE environment SET name = $1, env_type = $2, config_json = $3 WHERE id = $4 AND tenant_id = $5")
        .bind(&req.name).bind(req.env_type.unwrap_or_else(|| "test".into())).bind(req.config.unwrap_or(json!({})).to_string())
        .bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn list_deployments(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT d.*, e.name AS env_name, e.env_type, p.name AS project_name FROM deployment d JOIN environment e ON e.id = d.environment_id JOIN project p ON p.id = d.project_id WHERE d.tenant_id = $1 ORDER BY d.created_at DESC LIMIT 100")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| {
        let health_str = db::col_str(r, "health_json");
        let mut hj: Value = serde_json::from_str(&health_str).unwrap_or(json!({}));
        if let Some(o) = hj.as_object_mut() {
            if !o.contains_key("services") {
                o.insert("services".into(), json!([]));
            }
            if !o.contains_key("rootDiskUsedPct") {
                o.insert("rootDiskUsedPct".into(), json!(0));
            }
        }
        json!({
            "id": db::col_str(r, "id"), "build_id": db::col_str(r, "build_id"), "buildId": db::col_str(r, "build_id"),
            "project_id": db::col_str(r, "project_id"), "projectName": db::col_str(r, "project_name"), "project_name": db::col_str(r, "project_name"),
            "environment_id": db::col_str(r, "environment_id"), "environment": db::col_str(r, "env_type"), "env_name": db::col_str(r, "env_name"),
            "strategy": db::col_str(r, "strategy"), "status": db::col_str(r, "status"), "rollback_of": db::col_opt(r, "rollback_of"),
            "rollbackOf": db::col_opt(r, "rollback_of"), "deployed_by": db::col_str(r, "deployed_by"), "deployedBy": db::col_str(r, "deployed_by"),
            "approved_by": db::col_opt(r, "approved_by"), "error": db::col_opt(r, "error"),
            "at": db::col_str(r, "created_at"), "created_at": db::col_str(r, "created_at"), "health": hj
        })
    }).collect())))
}

#[derive(Deserialize)]
struct DepReq { build_id: String, environment_id: String, strategy: Option<String> }
async fn create_deployment(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<DepReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let b = sqlx::query("SELECT status, project_id FROM build WHERE id = $1 AND tenant_id = $2").bind(&req.build_id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("构建不存在"))?;
    if db::col_str(&b, "status") != "succeeded" { return Err(AppError::bad("只能部署状态为 succeeded 的构建")); }
    let env_row = sqlx::query("SELECT project_id FROM environment WHERE id = $1 AND tenant_id = $2").bind(&req.environment_id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("环境不存在"))?;
    if db::col_str(&env_row, "project_id") != db::col_str(&b, "project_id") {
        return Err(AppError::bad("目标环境不属于该构建所属项目"));
    }
    let dep_id = engine::create_and_dispatch_deployment(&s, &auth.tenant_id, &req.build_id, &req.environment_id,
        &req.strategy.unwrap_or_else(|| "rolling".into()), &auth.actor(), &auth.role, None, false).await.map_err(AppError::bad)?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "deployment.create", "deployment", &dep_id, "ok", &format!("build={}", req.build_id)).await;
    Ok(Json(json!({ "id": dep_id })))
}

#[derive(Deserialize)]
struct ApproveReq { approve: bool }
async fn approve_deployment(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<ApproveReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let row = sqlx::query("SELECT status FROM deployment WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("部署记录不存在"))?;
    if db::col_str(&row, "status") != "awaiting_approval" { return Err(AppError::bad("该部署不在待审批状态")); }
    if req.approve {
        sqlx::query("UPDATE deployment SET status = 'queued', approved_by = $1 WHERE id = $2").bind(&auth.username).bind(&id).execute(&s.db).await?;
        engine::spawn_deployment(s.clone(), id.clone());
    } else {
        sqlx::query("UPDATE deployment SET status = 'canceled', approved_by = $1, finished_at = $2 WHERE id = $3").bind(&auth.username).bind(db::now_ts()).bind(&id).execute(&s.db).await?;
    }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "deployment.approve", "deployment", &id, "ok", &format!("approve={}", req.approve)).await;
    Ok(Json(json!({ "ok": true })))
}

async fn rollback_deployment(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let cur = sqlx::query("SELECT environment_id, build_id FROM deployment WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("部署记录不存在"))?;
    let env_id = db::col_str(&cur, "environment_id");
    let prev = sqlx::query("SELECT build_id FROM deployment WHERE environment_id = $1 AND tenant_id = $2 AND status = 'succeeded' AND build_id != $3 ORDER BY created_at DESC LIMIT 1")
        .bind(&env_id).bind(&auth.tenant_id).bind(db::col_str(&cur, "build_id")).fetch_optional(&s.db).await?;
    let Some(prev) = prev else { return Err(AppError::bad("没有可回滚到的历史成功部署")); };
    let prev_build = db::col_str(&prev, "build_id");
    let dep_id = engine::create_and_dispatch_deployment(&s, &auth.tenant_id, &prev_build, &env_id, "rollback", &auth.actor(), &auth.role, Some(&id), false)
        .await.map_err(AppError::bad)?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "deployment.rollback", "deployment", &dep_id, "ok", &format!("rollback_of={id} -> build={prev_build}")).await;
    Ok(Json(json!({ "id": dep_id, "rollback_to_build": prev_build })))
}

// ─────────────── 目标机与环境探测 ───────────────

async fn list_targets(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let force = q.get("refresh").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false);
    let local_toolchains = crate::toolchain::detect_installs_cached(&s, &auth.tenant_id, force).await;
    let pick_raw = |tool: &str| -> String {
        local_toolchains.iter()
            .find(|i| i.tool == tool && i.version != "?" && i.default)
            .or_else(|| local_toolchains.iter().find(|i| i.tool == tool && i.version != "?"))
            .map(|i| if !i.raw.is_empty() { i.raw.clone() } else { i.version.clone() })
            .unwrap_or_default()
    };
    let local_probe = json!({
        "java": pick_raw("java"),
        "node": pick_raw("node"),
        "maven": pick_raw("maven"),
        "rust": pick_raw("rust"),
        "go": pick_raw("go"),
    });
    let has_pwsh = crate::shell::find_in_path("pwsh").is_some();
    Ok(Json(json!({
        "local_probe": local_probe,
        "local_toolchains": local_toolchains,
        "server_os": std::env::consts::OS,
        "has_pwsh": has_pwsh
    })))
}

#[derive(Deserialize)]
struct ToolchainInstallReq { tool: String, path: String, server_id: Option<String> }

async fn add_toolchain_install(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ToolchainInstallReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let tool = req.tool.trim().to_string();
    let path = req.path.trim().to_string();
    let server_id = req.server_id.unwrap_or_default().trim().to_string();
    if path.is_empty() { return Err(AppError::bad("请填写路径")); }
    let (bin_name, version_args, is_builtin) = if crate::toolchain::TOOLS.contains(&tool.as_str()) {
        (crate::toolchain::bin_name(&tool).to_string(), String::new(), true)
    } else {
        let ct = crate::toolchain::load_custom_types(&s, &auth.tenant_id).await.into_iter().find(|t| t.key == tool)
            .ok_or_else(|| AppError::bad("不支持的工具类型"))?;
        (ct.bin, ct.version_args, false)
    };
    if !server_id.is_empty() {
        // 服务器或探针节点上的自定义路径：不能用本机文件系统校验，改为插入后通过 SSH 或探针探测验证
        let srv_ok = sqlx::query("SELECT id FROM server WHERE id = $1 AND tenant_id = $2")
            .bind(&server_id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.is_some();
        let agent_ok = if srv_ok {
            false
        } else {
            sqlx::query("SELECT id FROM agent WHERE id = $1 AND tenant_id = $2")
                .bind(&server_id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.is_some()
        };
        if !srv_ok && !agent_ok { return Err(AppError::bad("服务器或探针不存在或不属于当前团队")); }
        if agent_ok && !s.agents.is_online(&server_id).await {
            return Err(AppError::bad("探针当前离线，无法校验自定义路径"));
        }
        let id = db::new_id();
        sqlx::query("INSERT INTO toolchain_install (id, tenant_id, tool, path, server_id, created_at) VALUES ($1,$2,$3,$4,$5,$6)")
            .bind(&id).bind(&auth.tenant_id).bind(&tool).bind(&path).bind(&server_id).bind(db::now_ts()).execute(&s.db).await?;
        if agent_ok {
            let list = match crate::agent::probe_agent_toolchains(&s, &auth.tenant_id, &server_id).await {
                Ok(l) => l,
                Err(e) => {
                    sqlx::query("DELETE FROM toolchain_install WHERE id = $1").bind(&id).execute(&s.db).await.ok();
                    return Err(AppError::bad(format!("探针探测失败: {e}")));
                }
            };
            if let Some(inst) = list.iter().find(|i| i.id.as_deref() == Some(id.as_str()) && i.version != "?") {
                db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.install.add", "toolchain_install", &id, "ok", &format!("{tool} {path} agent={server_id}")).await;
                return Ok(Json(json!({ "id": id, "tool": tool, "version": inst.version, "raw": inst.raw, "path": inst.path, "source": "custom" })));
            }
            let detail_err = list.iter()
                .find(|i| i.id.as_deref() == Some(id.as_str()))
                .map(|i| i.raw.trim())
                .filter(|r| !r.is_empty() && *r != "路径不可用")
                .map(|r| format!("探针无法识别该路径版本：{r}（可填可执行文件本身或安装目录）"))
                .unwrap_or_else(|| "探针该路径下未找到可执行文件或无法识别版本（可填可执行文件本身或安装目录）".to_string());
            sqlx::query("DELETE FROM toolchain_install WHERE id = $1").bind(&id).execute(&s.db).await.ok();
            crate::agent::trigger_agent_probe_best_effort(&s, &auth.tenant_id, &server_id).await;
            return Err(AppError::bad(detail_err));
        }
        let list = match crate::toolchain::detect_remote_installs(&s, &auth.tenant_id, &server_id).await {
            Ok(l) => l,
            Err(e) => {
                sqlx::query("DELETE FROM toolchain_install WHERE id = $1").bind(&id).execute(&s.db).await.ok();
                return Err(AppError::bad(format!("服务器探测失败: {e}")));
            }
        };
        if let Some(inst) = list.iter().find(|i| i.id.as_deref() == Some(id.as_str())) {
            db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.install.add", "toolchain_install", &id, "ok", &format!("{tool} {path} server={server_id}")).await;
            return Ok(Json(json!({ "id": id, "tool": tool, "version": inst.version, "raw": inst.raw, "path": inst.path, "source": "custom" })));
        }
        sqlx::query("DELETE FROM toolchain_install WHERE id = $1").bind(&id).execute(&s.db).await.ok();
        return Err(AppError::bad("该路径下未找到可执行文件或无法识别版本（可填可执行文件本身或安装目录）"));
    }
    let bin = crate::toolchain::resolve_custom_bin(&bin_name, &path).ok_or_else(|| AppError::bad("该路径下未找到可执行文件（可填可执行文件本身或安装目录）"))?;
    let fallback_jh = crate::toolchain::detect_local_java_home(&s, &auth.tenant_id).await;
    let probed = if is_builtin {
        crate::toolchain::probe_bin_with_java(&bin, &tool, fallback_jh.as_deref()).await
    } else {
        crate::toolchain::probe_custom_bin_with_java(&bin, &version_args, fallback_jh.as_deref()).await
    };
    let (version, raw) = probed.ok_or_else(|| AppError::bad("无法识别该路径的工具版本"))?;
    let id = db::new_id();
    sqlx::query("INSERT INTO toolchain_install (id, tenant_id, tool, path, created_at) VALUES ($1,$2,$3,$4,$5)")
        .bind(&id).bind(&auth.tenant_id).bind(&tool).bind(&path).bind(db::now_ts()).execute(&s.db).await?;
    crate::toolchain::invalidate_local_cache(&s, &auth.tenant_id).await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.install.add", "toolchain_install", &id, "ok", &format!("{tool} {path}")).await;
    Ok(Json(json!({ "id": id, "tool": tool, "version": version, "raw": raw, "path": bin.display().to_string(), "source": "custom" })))
}

async fn delete_toolchain_install(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT server_id FROM toolchain_install WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("自定义路径不存在"))?;
    let server_id = db::col_str(&row, "server_id");
    sqlx::query("DELETE FROM toolchain_install WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if !server_id.is_empty() && s.agents.is_online(&server_id).await {
        crate::agent::trigger_agent_probe_best_effort(&s, &auth.tenant_id, &server_id).await;
    } else if server_id.is_empty() {
        crate::toolchain::invalidate_local_cache(&s, &auth.tenant_id).await;
    }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.install.delete", "toolchain_install", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ToolchainTypeReq { key: String, label: String, bin: String, version_args: Option<String> }

fn valid_toolchain_key(k: &str) -> bool {
    let mut cs = k.chars();
    match cs.next() { Some(c) if c.is_ascii_lowercase() => {}, _ => return false }
    k.len() <= 24 && k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

async fn list_toolchain_types(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let ts = crate::toolchain::load_custom_types(&s, &auth.tenant_id).await;
    Ok(Json(serde_json::to_value(ts).unwrap_or(json!([]))))
}

async fn create_toolchain_type(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ToolchainTypeReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let key = req.key.trim().to_lowercase();
    let label = req.label.trim().to_string();
    let bin = req.bin.trim().to_string();
    if !valid_toolchain_key(&key) { return Err(AppError::bad("插件标识需以小写字母开头，仅含小写字母/数字/下划线，最长 24 位")); }
    if ["jdk", "maven", "node", "rust", "go", "java"].contains(&key.as_str()) { return Err(AppError::bad("该标识为内置插件保留")); }
    if label.is_empty() || bin.is_empty() { return Err(AppError::bad("请填写名称和可执行文件名")); }
    if sqlx::query("SELECT id FROM toolchain_type WHERE tenant_id = $1 AND key = $2").bind(&auth.tenant_id).bind(&key).fetch_optional(&s.db).await?.is_some() {
        return Err(AppError::bad("插件标识已存在"));
    }
    let version_args = req.version_args.unwrap_or_default().trim().to_string();
    let version_args = if version_args.is_empty() { "--version".to_string() } else { version_args };
    let id = db::new_id();
    sqlx::query("INSERT INTO toolchain_type (id, tenant_id, key, label, bin, version_args, created_at) VALUES ($1,$2,$3,$4,$5,$6,$7)")
        .bind(&id).bind(&auth.tenant_id).bind(&key).bind(&label).bind(&bin).bind(&version_args).bind(db::now_ts()).execute(&s.db).await?;
    crate::toolchain::invalidate_local_cache(&s, &auth.tenant_id).await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.type.create", "toolchain_type", &id, "ok", &format!("{key} {bin}")).await;
    Ok(Json(json!({ "id": id })))
}

async fn delete_toolchain_type(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT key FROM toolchain_type WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("自定义插件不存在"))?;
    let key = db::col_str(&row, "key");
    sqlx::query("DELETE FROM toolchain_type WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    sqlx::query("DELETE FROM toolchain_install WHERE tenant_id = $1 AND tool = $2").bind(&auth.tenant_id).bind(&key).execute(&s.db).await?;
    crate::toolchain::invalidate_local_cache(&s, &auth.tenant_id).await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.type.delete", "toolchain_type", &id, "ok", &key).await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct CheckTargetReq { server: String, services: Option<Vec<String>> }
async fn check_target(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<CheckTargetReq>) -> ApiResult<Json<Value>> {
    let sid = s.mcp.resolve_server(&req.server).await.map_err(AppError::bad)?;
    let mut args = json!({ "serverId": sid });
    if let Some(svcs) = req.services { args["services"] = json!(svcs); }
    let v = s.mcp.call_tool("check_server", args, 30).await.map_err(AppError::bad)?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "target.check", "target", &req.server, "ok", "").await;
    Ok(Json(v))
}

// ─────────────── 凭据（加密，只写不回显） ───────────────

async fn list_credentials(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT id, name, kind, project_id, updated_at FROM credential WHERE tenant_id = $1 ORDER BY updated_at DESC").bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "kind": db::col_str(r, "kind"),
        "project_id": db::col_opt(r, "project_id"), "scope": db::col_opt(r, "project_id").unwrap_or_else(|| "全团队".into()),
        "updated_at": db::col_str(r, "updated_at"), "hint": "••••••"
    })).collect())))
}

#[derive(Deserialize)]
struct CredReq { name: String, kind: Option<String>, project_id: Option<String>, value: String }
async fn create_credential(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<CredReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if req.value.is_empty() { return Err(AppError::bad("密文值不能为空")); }
    if req.value.len() > 8192 { return Err(AppError::bad("凭据过长")); }
    let ct = crypto::seal(&s.key, &req.value).map_err(AppError::internal)?;
    let id = db::new_id();
    sqlx::query("INSERT INTO credential (id, tenant_id, project_id, name, kind, ciphertext, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.project_id).bind(&req.name).bind(req.kind.unwrap_or_else(|| "secret".into())).bind(ct).bind(db::now_ts())
        .execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "credential.create", "credential", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id })))
}

async fn delete_credential(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    sqlx::query("DELETE FROM credential WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "credential.delete", "credential", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

// ─────────────── 告警规则与投递 ───────────────

async fn list_alert_rules(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT * FROM alert_rule WHERE tenant_id = $1 ORDER BY created_at DESC").bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "event": db::col_str(r, "event"),
        "channel": db::col_str(r, "channel"), "target": db::col_str(r, "target"),
        "has_secret": !db::col_str(r, "secret_ciphertext").is_empty(),
        "enabled": db::col_i64(r, "enabled") != 0
    })).collect())))
}

#[derive(Deserialize)]
struct AlertRuleReq {
    name: String, event: String, channel: String, target: String, enabled: Option<bool>,
    secret: Option<String>, clear_secret: Option<bool>,
}
fn validate_alert_channel(ch: &str) -> Result<String, AppError> {
    match ch.trim() {
        "webhook" | "feishu" | "dingtalk" | "wecom" | "email" => Ok(ch.trim().to_string()),
        other => Err(AppError::bad(format!("不支持的通知通道: {other}（支持 webhook / feishu / dingtalk / wecom / email）"))),
    }
}
async fn create_alert_rule(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<AlertRuleReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let channel = validate_alert_channel(&req.channel)?;
    if channel == "email" {
        crate::notify::parse_recipients(&req.target).map_err(AppError::bad)?;
    }
    let secret_ct = if let Some(sec) = req.secret.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        crypto::seal(&s.key, sec).map_err(AppError::internal)?
    } else {
        String::new()
    };
    let id = db::new_id();
    sqlx::query("INSERT INTO alert_rule (id, tenant_id, name, event, channel, target, enabled, secret_ciphertext, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.name).bind(&req.event).bind(&channel).bind(&req.target)
        .bind(if req.enabled.unwrap_or(true) { 1 } else { 0 }).bind(&secret_ct).bind(db::now_ts()).execute(&s.db).await?;
    Ok(Json(json!({ "id": id })))
}

async fn update_alert_rule(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<AlertRuleReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let channel = validate_alert_channel(&req.channel)?;
    if channel == "email" {
        crate::notify::parse_recipients(&req.target).map_err(AppError::bad)?;
    }
    sqlx::query("UPDATE alert_rule SET name = $1, event = $2, channel = $3, target = $4, enabled = $5 WHERE id = $6 AND tenant_id = $7")
        .bind(&req.name).bind(&req.event).bind(&channel).bind(&req.target).bind(if req.enabled.unwrap_or(true) { 1 } else { 0 })
        .bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if req.clear_secret.unwrap_or(false) {
        sqlx::query("UPDATE alert_rule SET secret_ciphertext = '' WHERE id = $1 AND tenant_id = $2")
            .bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    } else if let Some(sec) = req.secret.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        let ct = crypto::seal(&s.key, sec).map_err(AppError::internal)?;
        sqlx::query("UPDATE alert_rule SET secret_ciphertext = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(&ct).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    Ok(Json(json!({ "ok": true })))
}

async fn delete_alert_rule(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    sqlx::query("DELETE FROM alert_rule WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn test_alert_rule(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    engine::dispatch_alert_test(&s, &auth.tenant_id, &id).await.map(|msg| Json(json!({ "ok": true, "detail": msg }))).map_err(AppError::bad)
}

async fn list_alert_deliveries(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT * FROM alert_delivery WHERE tenant_id = $1 ORDER BY ts DESC LIMIT 100").bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "event": db::col_str(r, "event"), "channel": db::col_str(r, "channel"),
        "status": db::col_str(r, "status"), "detail": db::col_str(r, "detail"), "ts": db::col_str(r, "ts")
    })).collect())))
}

// ─────────────── 审计 ───────────────

async fn query_audit_rows(s: &Arc<AppState>, tenant_id: &str, q: &HashMap<String, String>, limit: i64) -> ApiResult<Vec<sqlx::postgres::PgRow>> {
    let mut sql = "SELECT * FROM audit_log WHERE tenant_id = $1".to_string();
    let mut binds: Vec<String> = vec![tenant_id.to_string()];
    let mut pos = 2;
    if let Some(a) = q.get("actor").filter(|s| !s.is_empty()) { sql.push_str(&format!(" AND actor LIKE ${pos}")); binds.push(format!("%{a}%")); pos += 1; }
    if let Some(a) = q.get("action").filter(|s| !s.is_empty()) { sql.push_str(&format!(" AND action LIKE ${pos}")); binds.push(format!("%{a}%")); pos += 1; }
    if let Some(r) = q.get("result").filter(|s| !s.is_empty()) { sql.push_str(&format!(" AND result = ${pos}")); binds.push(r.clone()); }
    sql.push_str(&format!(" ORDER BY ts DESC LIMIT {}", limit.min(5000).max(1)));
    let mut query = sqlx::query(&sql);
    for b in binds { query = query.bind(b); }
    Ok(query.fetch_all(&s.db).await?)
}

fn audit_item(r: &sqlx::postgres::PgRow) -> Value {
    let ts = db::col_str(r, "ts");
    json!({
        "id": db::col_str(r, "id"), "ts": ts, "actor": db::col_str(r, "actor"), "action": db::col_str(r, "action"),
        "target_type": db::col_str(r, "target_type"), "target_id": db::col_str(r, "target_id"),
        "target": format!("{} {}", db::col_str(r, "target_type"), db::col_str(r, "target_id")),
        "result": db::col_str(r, "result"), "detail": db::col_str(r, "detail")
    })
}

async fn list_audit(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let rows = query_audit_rows(&s, &auth.tenant_id, &q, 500).await?;
    Ok(Json(Value::Array(rows.iter().map(audit_item).collect())))
}

async fn export_audit(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Response> {
    auth.require("admin")?;
    let rows = query_audit_rows(&s, &auth.tenant_id, &q, 5000).await?;
    let esc = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let mut csv = String::from("\u{feff}ts,actor,action,target_type,target_id,result,detail\n");
    for r in &rows {
        csv.push_str(&format!("{},{},{},{},{},{},{}\n",
            esc(&db::col_str(r, "ts")), esc(&db::col_str(r, "actor")), esc(&db::col_str(r, "action")),
            esc(&db::col_str(r, "target_type")), esc(&db::col_str(r, "target_id")), esc(&db::col_str(r, "result")), esc(&db::col_str(r, "detail"))));
    }
    Ok(Response::builder().header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(header::CONTENT_DISPOSITION, "attachment; filename=\"audit.csv\"").body(Body::from(csv)).unwrap())
}

// ─────────────── SPA 静态资源 ───────────────

async fn spa_fallback(State(s): State<Arc<AppState>>, uri: axum::http::Uri) -> Response {
    if uri.path().starts_with("/api/") { return AppError::not_found("API 不存在").into_response(); }
    let rel = uri.path().trim_start_matches('/');
    let candidate = if rel.is_empty() { s.cfg.web_dir.join("index.html") } else { s.cfg.web_dir.join(rel) };
    let canon_root = std::fs::canonicalize(&s.cfg.web_dir);
    let path = if candidate.is_file() {
        if let Ok(cr) = &canon_root {
            if let Ok(cc) = std::fs::canonicalize(&candidate) {
                if cc.starts_with(cr) { cc } else { s.cfg.web_dir.join("index.html") }
            } else { s.cfg.web_dir.join("index.html") }
        } else { candidate }
    } else { s.cfg.web_dir.join("index.html") };
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let ct = mime_guess::from_path(&path).first_or_octet_stream().to_string();
            Response::builder().header(header::CONTENT_TYPE, ct).body(Body::from(bytes)).unwrap()
        }
        Err(_) => (StatusCode::NOT_FOUND, "web/dist not found, run npm run build in web/").into_response(),
    }
}


// ─────────────── DAG Dry Run 预检 / 审批节点 / 仓库工作流文件 ───────────────

#[derive(Default, Deserialize)]
pub(crate) struct DryRunReq {
    pub jobs: Option<Value>,
    pub steps: Option<Value>,
    pub yaml: Option<String>,
    pub target: Option<String>,
    pub toolchain: Option<Value>,
}

fn norm_agent_tc_ver(tool: &str, v: &str, raw: &str) -> String {
    let trimmed = v.trim();
    if tool == "java" {
        if let Some(rest) = trimmed.strip_prefix("1.") { return rest.split('.').next().unwrap_or(trimmed).to_string(); }
        if let Some(major) = trimmed.split('.').next().filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())) {
            return major.to_string();
        }
        if let Some(n) = crate::toolchain::version_from_raw("java", raw) { return n; }
    } else if tool == "node" {
        let s = trimmed.trim_start_matches('v');
        if let Some(major) = s.split('.').next().filter(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit())) {
            return major.to_string();
        }
    } else if tool == "maven" {
        let parts: Vec<&str> = trimmed.split('.').collect();
        if parts.len() >= 2 && parts[0].chars().all(|c| c.is_ascii_digit()) && parts[1].chars().all(|c| c.is_ascii_digit()) {
            return format!("{}.{}", parts[0], parts[1]);
        }
    }
    trimmed.to_string()
}

async fn workflow_dry_run(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<DryRunReq>) -> ApiResult<Json<Value>> {
    Ok(Json(evaluate_dry_run(&s, &auth.tenant_id, req).await?))
}

pub(crate) async fn evaluate_dry_run(s: &Arc<AppState>, tenant_id: &str, req: DryRunReq) -> ApiResult<Value> {
    let jobs: Vec<crate::workflow::WorkflowJob> = if let Some(Value::Array(arr)) = req.jobs.as_ref().filter(|v| v.as_array().map(|a| !a.is_empty()).unwrap_or(false)) {
        serde_json::from_value(Value::Array(arr.clone())).map_err(|e| AppError::bad(format!("jobs 格式错误: {e}")))?
    } else if let Some(y) = req.yaml.as_deref().filter(|s| !s.trim().is_empty()) {
        crate::workflow::yaml_to_workflow_jobs(y).map_err(AppError::bad)?
    } else {
        let steps_arr = req.steps.and_then(|v| v.as_array().cloned()).unwrap_or_default();
        vec![crate::workflow::WorkflowJob {
            key: "main".into(),
            job_key: "main".into(),
            name: "主执行分支".into(),
            steps: steps_arr,
            toolchain: req.toolchain.unwrap_or(json!({})),
            env: json!({}),
            artifacts: json!([]),
            target: req.target.unwrap_or_else(|| "local".into()),
            server: String::new(),
            needs: Vec::new(),
            checkout: None,
            checkout_mode: None,
        }]
    };

    let multi = jobs.len() > 1;
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut levels: Vec<Vec<String>> = Vec::new();
    let mut job_stages: Vec<Vec<String>> = Vec::new();
    let mut toolchain_report: Vec<Value> = Vec::new();
    let mut total_steps = 0usize;

    // Job 级 needs 校验与分层
    let job_keys: std::collections::HashSet<&str> = jobs.iter().map(|j| j.key.as_str()).filter(|k| !k.is_empty()).collect();
    if multi {
        let mut by_key_idx: HashMap<&str, usize> = HashMap::new();
        for (i, j) in jobs.iter().enumerate() {
            if !j.key.is_empty() { by_key_idx.insert(j.key.as_str(), i); }
        }
        for j in &jobs {
            for n in &j.needs {
                if !job_keys.contains(n.as_str()) {
                    errors.push(format!("分支「{}」依赖的上游分支「{n}」不存在", j.name));
                }
            }
        }
        let mut indeg = vec![0usize; jobs.len()];
        let mut adj = vec![Vec::<usize>::new(); jobs.len()];
        for (i, j) in jobs.iter().enumerate() {
            for n in &j.needs {
                if let Some(&u) = by_key_idx.get(n.as_str()) {
                    if u != i { adj[u].push(i); indeg[i] += 1; }
                }
            }
        }
        let mut cur: Vec<usize> = (0..jobs.len()).filter(|&i| indeg[i] == 0).collect();
        let mut visited = 0usize;
        while !cur.is_empty() {
            job_stages.push(cur.iter().map(|&i| jobs[i].name.clone()).collect());
            let mut next = Vec::new();
            for u in cur {
                visited += 1;
                for &v in &adj[u] {
                    indeg[v] -= 1;
                    if indeg[v] == 0 { next.push(v); }
                }
            }
            cur = next;
        }
        if visited < jobs.len() {
            errors.push("检测到分支 needs 依赖闭环，请检查分支依赖关系".into());
        }
    }

    for (jidx, job) in jobs.iter().enumerate() {
        let pfx = if multi { format!("分支「{}」：", job.name) } else { String::new() };
        let steps: Vec<Step> = match serde_json::from_value(Value::Array(job.steps.clone())) {
            Ok(v) => v,
            Err(e) => { errors.push(format!("{pfx}步骤格式错误: {e}")); continue; }
        };
        total_steps += steps.len();
        let graph = match crate::dag::validate_graph(&steps) {
            Ok(g) => Some(g),
            Err(e) => { errors.push(format!("{pfx}{e}")); None }
        };
        for (i, st) in steps.iter().enumerate() {
            if let Some(expr) = st.if_expr.as_deref().filter(|s| !s.trim().is_empty()) {
                if let Err(e) = crate::dag::validate_condition(expr) {
                    errors.push(format!("{pfx}步骤 {}({}) 条件语法错误: {}", i + 1, st.name, e));
                }
            }
            match st.kind.as_str() {
                "shell" | "deploy" => {
                    if st.cmd.as_deref().unwrap_or("").trim().is_empty() {
                        errors.push(format!("{pfx}步骤「{}」缺少 run 命令", st.name));
                    }
                }
                "remote_action" => {
                    if st.action_id.as_deref().unwrap_or("").trim().is_empty() {
                        errors.push(format!("{pfx}步骤「{}」缺少 action_id", st.name));
                    }
                }
                "upload" => {
                    if let Some(sid) = st.server_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                        let srow = sqlx::query("SELECT protocol FROM server WHERE id = $1 AND tenant_id = $2")
                            .bind(sid).bind(tenant_id).fetch_optional(&s.db).await?;
                        match srow {
                            None => errors.push(format!("{pfx}步骤「{}」的目标服务器不存在", st.name)),
                            Some(sr) => {
                                let proto = db::col_str(&sr, "protocol");
                                if !matches!(proto.as_str(), "ssh" | "sftp" | "ftp") {
                                    errors.push(format!("{pfx}步骤「{}」的目标服务器协议 {proto} 不支持上传", st.name));
                                }
                            }
                        }
                    } else {
                        errors.push(format!("{pfx}步骤「{}」缺少目标服务器 server_id", st.name));
                    }
                }
                _ => {}
            }
            if st.kind == "shell" && st.cmd.as_deref().unwrap_or("").contains("deploy") {
                warnings.push(format!("{pfx}步骤「{}」包含部署动作，失败会中断后续依赖它的节点", st.name));
            }
        }
        if jidx == 0 {
            if let Some(g) = graph {
                let mut lv_of: Vec<usize> = vec![0; steps.len()];
                for &i in &g.topo_order {
                    lv_of[i] = g.preds[i].iter().map(|&p| lv_of[p] + 1).max().unwrap_or(0);
                }
                let max_lv = lv_of.iter().max().copied().unwrap_or(0);
                for lv in 0..=max_lv {
                    levels.push(steps.iter().enumerate().filter(|(i, _)| lv_of[*i] == lv).map(|(_, s)| s.name.clone()).collect());
                }
                let roots: Vec<&str> = (0..steps.len()).filter(|i| g.preds[*i].is_empty()).map(|i| steps[i].name.as_str()).collect();
                if roots.len() > 1 {
                    warnings.push(format!("{pfx}存在 {} 个并行入口节点（无上游连线）：{}，它们会同时启动执行", roots.len(), roots.join("、 ")));
                }
            }
        }

        let tk = if job.target.trim().is_empty() { "local" } else { job.target.trim() };
        match tk {
            "local" => {
                if !cfg!(windows) {
                    for st in &steps {
                        if st.shell.as_deref().map(|v| v.eq_ignore_ascii_case("cmd")).unwrap_or(false) {
                            warnings.push(format!("{pfx}步骤「{}」指定了 CMD，但当前主服务端并非 Windows", st.name));
                        }
                    }
                }
                let rep = engine::dry_run_toolchain(s, tenant_id, &job.toolchain).await;
                for mut t in rep {
                    if !t["ok"].as_bool().unwrap_or(false) {
                        errors.push(format!(
                            "{pfx}本机工具链不匹配：{} 要求 {}，实际 {}",
                            t["tool"].as_str().unwrap_or(""),
                            t["want"].as_str().unwrap_or(""),
                            t["got"].as_str().unwrap_or("未安装")
                        ));
                    }
                    if multi { t["job"] = json!(job.name); }
                    toolchain_report.push(t);
                }
            }
            "agent" => {
                match s.agents.inspect_agent_selector(&s.db, tenant_id, &job.server).await {
                    Err(e) => errors.push(format!("{pfx}{e}")),
                    Ok(matched) => {
                        let has_shell = steps.iter().any(|st| matches!(st.kind.as_str(), "shell" | "deploy"));
                        if has_shell && matched.iter().all(|(a, _)| a.security_mode == kunai_agent_proto::SecurityMode::PluginOnly) {
                            errors.push(format!("{pfx}匹配探针均处于 plugin_only 安全模式，禁止执行 Shell/部署脚本"));
                        }
                        if matched.iter().all(|(a, _)| !a.os.eq_ignore_ascii_case("windows")) {
                            for st in &steps {
                                if st.shell.as_deref().map(|v| v.eq_ignore_ascii_case("cmd")).unwrap_or(false) {
                                    warnings.push(format!("{pfx}步骤「{}」指定了 CMD，但匹配探针非 Windows 节点", st.name));
                                }
                            }
                        }
                        if let Some(tc_obj) = job.toolchain.as_object() {
                            for (k, v) in tc_obj {
                                let Some(want) = v.as_str().map(str::trim).filter(|x| !x.is_empty() && *x != "system") else { continue };
                                let tool = if k == "jdk" { "java" } else { k.as_str() };
                                let mut found_info: Option<(String, String, String)> = None;
                                for (ag, tcs) in &matched {
                                    if let Some(hit) = tcs.iter().find(|t| {
                                        if t.version == "?" { return false; }
                                        let tn = if t.tool == "jdk" { "java" } else { t.tool.as_str() };
                                        if tn != tool { return false; }
                                        let nv = norm_agent_tc_ver(tool, &t.version, &t.raw);
                                        crate::toolchain::version_matches(tool, want, &nv)
                                            || crate::toolchain::version_matches(tool, want, &t.version)
                                    }) {
                                        found_info = Some((ag.name.clone(), hit.version.clone(), hit.path.clone()));
                                        break;
                                    }
                                }
                                let ag_label = matched.iter().map(|(a, _)| a.name.as_str()).collect::<Vec<_>>().join("/");
                                match found_info {
                                    Some((ag_name, ver, path)) => {
                                        toolchain_report.push(json!({
                                            "job": job.name, "target": format!("agent:{ag_name}"),
                                            "tool": k, "want": want, "got": ver, "raw": path, "ok": true
                                        }));
                                    }
                                    None => {
                                        errors.push(format!("{pfx}探针「{ag_label}」未找到匹配的 {k} {want}"));
                                        toolchain_report.push(json!({
                                            "job": job.name, "target": format!("agent:{ag_label}"),
                                            "tool": k, "want": want, "got": "未安装", "raw": "", "ok": false
                                        }));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "ssh" => {
                let sid = job.server.trim();
                if sid.is_empty() {
                    errors.push(format!("{pfx}执行位置为 SSH，但未指定目标服务器"));
                } else {
                    let srow = sqlx::query("SELECT name, protocol FROM server WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
                        .bind(tenant_id).bind(sid).fetch_optional(&s.db).await?;
                    match srow {
                        None => errors.push(format!("{pfx}SSH 服务器「{sid}」不存在")),
                        Some(sr) => {
                            let proto = db::col_str(&sr, "protocol");
                            if proto != "ssh" && proto != "sftp" {
                                errors.push(format!("{pfx}服务器「{}」协议 {proto} 不支持 SSH 执行", db::col_str(&sr, "name")));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Ok(json!({
        "ok": errors.is_empty(),
        "errors": errors,
        "warnings": warnings,
        "levels": levels,
        "job_stages": job_stages,
        "toolchain_report": toolchain_report,
        "steps_count": total_steps,
        "jobs_count": jobs.len()
    }))
}

/// 审批权限：管理员始终可审批；节点指定了 approvers（用户名 或 role:<角色>）时，名单内非 viewer 成员也可审批
fn can_approve_step(auth: &Auth, approvers: &[String]) -> bool {
    if auth.role == "viewer" { return false; }
    if auth.role == "admin" { return true; }
    let role_key = format!("role:{}", auth.role);
    approvers.iter().any(|a| a == &auth.username || a == &role_key)
}

#[derive(Deserialize)]
struct StepApprovalReq { step_index: i64, approve: bool }
async fn decide_step_approval(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<StepApprovalReq>) -> ApiResult<Json<Value>> {
    let gate = sqlx::query("SELECT g.status, g.required_approvers FROM approval_gate g JOIN build b ON b.id = g.build_id WHERE g.build_id = $1 AND g.step_index = $2 AND b.tenant_id = $3")
        .bind(&id).bind(req.step_index).bind(&auth.tenant_id).fetch_optional(&s.db).await?;
    let gate = gate.ok_or_else(|| AppError::bad("该节点不在待审批状态（可能已处理）"))?;
    if db::col_str(&gate, "status") != "pending" { return Err(AppError::bad("该节点不在待审批状态（可能已处理）")); }
    let approvers: Vec<String> = serde_json::from_str(&db::col_str(&gate, "required_approvers")).unwrap_or_default();
    if !can_approve_step(&auth, &approvers) { return Err(AppError::forbidden("当前账号无权审批该节点：需为节点指定审批人，或团队管理员")); }
    let r = sqlx::query("UPDATE approval_gate SET status = $1, approver = $2, decided_at = $3 WHERE build_id = $4 AND step_index = $5 AND status = 'pending'")
        .bind(if req.approve { "approved" } else { "rejected" }).bind(&auth.username).bind(db::now_ts()).bind(&id).bind(req.step_index).execute(&s.db).await?;
    if r.rows_affected() == 0 { return Err(AppError::bad("该节点不在待审批状态（可能已处理）")); }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "build.step_approval", "build", &id, if req.approve { "ok" } else { "denied" }, &format!("step_index={} approve={}", req.step_index, req.approve)).await;
    Ok(Json(json!({ "ok": true })))
}

async fn pending_approvals(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT g.build_id, g.step_index, g.created_at, g.required_approvers, b.status, b.trigger_by FROM approval_gate g JOIN build b ON b.id = g.build_id WHERE g.status = 'pending' AND b.tenant_id = $1 ORDER BY g.created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| {
        let approvers: Vec<String> = serde_json::from_str(&db::col_str(r, "required_approvers")).unwrap_or_default();
        json!({
            "build_id": db::col_str(r, "build_id"), "step_index": db::col_i64(r, "step_index"), "created_at": db::col_str(r, "created_at"),
            "build_status": db::col_str(r, "status"), "trigger_by": db::col_str(r, "trigger_by"),
            "approvers": approvers, "can_approve": can_approve_step(&auth, &approvers)
        })
    }).collect())))
}

async fn scan_project_workflow_files(s: &Arc<AppState>, tenant_id: &str, id: &str, branch: &str) -> Result<Vec<(String, String)>, AppError> {
    let row = sqlx::query("SELECT repo_url, local_dir, git_cred_id FROM project WHERE id = $1 AND tenant_id = $2").bind(id).bind(tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("项目不存在"))?;
    let repo_url = db::col_str(&row, "repo_url");
    let local_dir = db::col_str(&row, "local_dir");
    let tmp = s.cfg.data_dir.join("tmp-repo-scan").join(db::new_id());
    let scan_root: std::path::PathBuf = if !repo_url.is_empty() {
        std::fs::create_dir_all(&tmp).ok();
        let mut ap_env = crate::git_auth::plain_git_env();
        let mut ap_guard = None;
        if let Some(tok) = crate::git_auth::decrypt_cred(s, tenant_id, &db::col_str(&row, "git_cred_id")).await {
            if let Ok(ap) = crate::git_auth::make_askpass(&tok) { ap_env = ap.env.clone(); ap_guard = Some(ap); }
        }
        let out = tokio::time::timeout(std::time::Duration::from_secs(40),
            tokio::process::Command::new("git").args(["clone", "--depth", "1", "--branch", branch, "--", &repo_url]).arg(&tmp).envs(&ap_env).stdin(std::process::Stdio::null()).output()).await;
        drop(ap_guard);
        match out {
            Ok(Ok(o)) if o.status.success() => tmp.clone(),
            Ok(Ok(o)) => { let _ = std::fs::remove_dir_all(&tmp); return Err(AppError::bad(format!("git clone 拉取失败: {}", String::from_utf8_lossy(&o.stderr).chars().take(300).collect::<String>()))); }
            _ => { let _ = std::fs::remove_dir_all(&tmp); return Err(AppError::bad("git clone 超时或失败")); }
        }
    } else if !local_dir.is_empty() { std::path::PathBuf::from(&local_dir) } else {
        return Err(AppError::bad("项目未配置 Git 仓库地址或本地目录"));
    };

    let mut files = Vec::new();
    let root_str = scan_root.display().to_string().trim_end_matches('/').to_string();
    for sub in [".kunai-flow", ".github/workflows"] {
        if let Ok(rd) = std::fs::read_dir(format!("{root_str}/{sub}")) {
            for e in rd.flatten().take(20) {
                let p = e.path();
                let ext_ok = p.extension().map(|x| x == "yml" || x == "yaml").unwrap_or(false);
                if p.is_file() && ext_ok {
                    let rel = format!("{sub}/{}", e.file_name().to_string_lossy());
                    if let Ok(content) = std::fs::read_to_string(&p) {
                        if content.len() <= 256 * 1024 { files.push((rel, content)); }
                    }
                }
            }
        }
    }
    if !repo_url.is_empty() { let _ = std::fs::remove_dir_all(&tmp); }
    Ok(files)
}

async fn repo_workflows(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT default_branch FROM project WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("项目不存在"))?;
    let branch = q.get("branch").cloned().filter(|b| !b.is_empty()).unwrap_or_else(|| db::col_str(&row, "default_branch"));
    let files = scan_project_workflow_files(&s, &auth.tenant_id, &id, &branch).await?
        .into_iter().map(|(path, content)| json!({ "path": path, "content": content })).collect::<Vec<_>>();
    Ok(Json(json!({ "files": files, "count": files.len() })))
}

#[derive(Deserialize)]
struct SyncWorkflowsReq { branch: Option<String> }

async fn sync_project_workflows(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<SyncWorkflowsReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &id).await?;
    let row = sqlx::query("SELECT default_branch FROM project WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("项目不存在"))?;
    let branch = req.branch.clone().filter(|b| !b.is_empty()).unwrap_or_else(|| db::col_str(&row, "default_branch"));
    let files = scan_project_workflow_files(&s, &auth.tenant_id, &id, &branch).await?;
    let mut created = Vec::new();
    let mut skipped = Vec::new();
    for (path, content) in files {
        let jobs = match crate::workflow::yaml_to_workflow_jobs(&content) {
            Ok(v) => v,
            Err(e) => { tracing::warn!("忽略仓库工作流 {path}: {e}"); skipped.push(json!({ "path": path, "reason": e })); continue; }
        };
        if jobs.is_empty() { continue; }
        let jobs_meta = serde_json::to_value(&jobs).unwrap_or(json!([]));
        let exists = sqlx::query("SELECT id FROM pipeline WHERE project_id = $1 AND repo_workflow_path = $2 AND tenant_id = $3")
            .bind(&id).bind(&path).bind(&auth.tenant_id).fetch_optional(&s.db).await?;
        if let Some(er) = exists {
            // 已存在时只刷新 job 列表（仓库 YAML 改了 matrix/job 名）
            let pid = db::col_str(&er, "id");
            sqlx::query("UPDATE pipeline SET jobs_json = $1 WHERE id = $2").bind(jobs_meta.to_string()).bind(&pid).execute(&s.db).await?;
            continue;
        }
        let name = crate::workflow::yaml_workflow_name(&content)
            .or_else(|| jobs.first().map(|j| j.name.clone())).filter(|s| !s.is_empty()).unwrap_or_else(|| path.clone());
        // 流水线行上的字段用于展示/兜底，实际每次触发按仓库 YAML 的 jobs 执行
        let first = &jobs[0];
        let mut tk = first.target.trim().to_lowercase();
        let mut ts = String::new();
        if !first.server.trim().is_empty() {
            if let Some(sr) = sqlx::query("SELECT id FROM server WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
                .bind(&auth.tenant_id).bind(first.server.trim()).fetch_optional(&s.db).await? { ts = db::col_str(&sr, "id"); }
            if tk.is_empty() { tk = "ssh".into(); }
        }
        if !["local", "docker", "ssh"].contains(&tk.as_str()) || tk.is_empty() { tk = "local".into(); ts.clear(); }
        if tk == "ssh" && ts.is_empty() { tk = "local".into(); }
        let pid = db::new_id();
        sqlx::query("INSERT INTO pipeline (id, tenant_id, project_id, name, trigger_kind, target_kind, target_server, steps_json, toolchain_json, env_json, artifacts_json, enabled, created_at, repo_workflow_path, jobs_json) VALUES ($1,$2,$3,$4,'manual',$5,$6,$7,$8,$9,$10,1,$11,$12,$13)")
            .bind(&pid).bind(&auth.tenant_id).bind(&id).bind(&name)
            .bind(&tk).bind(&ts)
            .bind(Value::Array(first.steps.clone()).to_string())
            .bind(first.toolchain.to_string())
            .bind(first.env.to_string())
            .bind(first.artifacts.to_string())
            .bind(db::now_ts()).bind(&path).bind(jobs_meta.to_string()).execute(&s.db).await?;
        db::audit(&s.db, &auth.tenant_id, &auth.actor(), "pipeline.sync", "pipeline", &pid, "ok", &path).await;
        created.push(json!({ "id": pid, "name": name, "path": path, "job_count": jobs.len() }));
    }
    Ok(Json(json!({ "count": created.len(), "created": created, "skipped": skipped })))
}

// ─────────────── 服务器管理（SFTP / FTP 上传目标） ───────────────

#[derive(Deserialize)]
struct ServerReq {
    name: String,
    protocol: String,
    host: String,
    port: Option<i64>,
    username: String,
    password: Option<String>,
    remote_dir: Option<String>,
}

fn normalize_server(req: &ServerReq) -> Result<(String, i64, String), AppError> {
    if req.name.trim().is_empty() || req.host.trim().is_empty() || req.username.trim().is_empty() {
        return Err(AppError::bad("名称、主机和用户名不能为空"));
    }
    let protocol = req.protocol.trim().to_lowercase();
    if !["sftp", "ftp", "ssh"].contains(&protocol.as_str()) { return Err(AppError::bad("协议仅支持 sftp / ftp / ssh")); }
    let port = req.port.unwrap_or(if protocol == "sftp" || protocol == "ssh" { 22 } else { 21 });
    if port < 1 || port > 65535 { return Err(AppError::bad("端口不合法")); }
    Ok((protocol, port, req.remote_dir.clone().unwrap_or_default().trim().to_string()))
}

fn server_row_json(r: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"),
        "protocol": db::col_str(r, "protocol"), "host": db::col_str(r, "host"),
        "port": db::col_i64(r, "port"), "username": db::col_str(r, "username"),
        "remote_dir": db::col_str(r, "remote_dir"), "created_at": db::col_str(r, "created_at"),
        "has_password": r.get::<bool, _>("has_password")
    })
}

async fn list_servers(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT id, name, protocol, host, port, username, remote_dir, created_at, (password_ciphertext <> '') AS has_password FROM server WHERE tenant_id = $1 ORDER BY created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(server_row_json).collect())))
}

async fn create_server(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ServerReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let (protocol, port, remote_dir) = normalize_server(&req)?;
    let pw = req.password.as_deref().unwrap_or("").trim();
    if pw.is_empty() { return Err(AppError::bad("请填写登录密码（加密存储，不回显）")); }
    let ct = crypto::seal(&s.key, pw).map_err(AppError::bad)?;
    let id = db::new_id();
    sqlx::query("INSERT INTO server (id, tenant_id, name, protocol, host, port, username, password_ciphertext, remote_dir, created_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
        .bind(&id).bind(&auth.tenant_id).bind(req.name.trim()).bind(&protocol).bind(req.host.trim())
        .bind(port).bind(req.username.trim()).bind(ct).bind(&remote_dir).bind(db::now_ts())
        .execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "server.create", "server", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id })))
}

async fn update_server(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<ServerReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let (protocol, port, remote_dir) = normalize_server(&req)?;
    let old = sqlx::query("SELECT password_ciphertext FROM server WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("服务器不存在"))?;
    let pw = req.password.as_deref().unwrap_or("").trim();
    let ct = if pw.is_empty() { db::col_str(&old, "password_ciphertext") } else { crypto::seal(&s.key, pw).map_err(AppError::bad)? };
    let r = sqlx::query("UPDATE server SET name=$1, protocol=$2, host=$3, port=$4, username=$5, password_ciphertext=$6, remote_dir=$7 WHERE id=$8 AND tenant_id=$9")
        .bind(req.name.trim()).bind(&protocol).bind(req.host.trim()).bind(port).bind(req.username.trim())
        .bind(ct).bind(&remote_dir).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if r.rows_affected() == 0 { return Err(AppError::not_found("服务器不存在")); }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "server.update", "server", &id, "ok", &req.name).await;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_server(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let r = sqlx::query("DELETE FROM server WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if r.rows_affected() == 0 { return Err(AppError::not_found("服务器不存在")); }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "server.delete", "server", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

async fn server_toolchains(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT protocol FROM server WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("服务器不存在"))?;
    let protocol = db::col_str(&row, "protocol");
    if protocol != "sftp" && protocol != "ssh" { return Err(AppError::bad("仅 SSH / SFTP 服务器支持插件探测")); }
    let list = crate::toolchain::detect_remote_installs(&s, &auth.tenant_id, &id).await.map_err(AppError::bad)?;
    Ok(Json(json!({ "installs": list })))
}

async fn test_server(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT protocol, host, port, username FROM server WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("服务器不存在"))?;
    let proto = db::col_str(&row, "protocol");
    if proto == "ssh" || proto == "sftp" {
        let user = db::col_str(&row, "username");
        let host = db::col_str(&row, "host");
        let port = db::col_i64(&row, "port");
        match crate::ssh::exec_output(&s, &auth.tenant_id, &id, "echo ssh-ok; pwd; hostname", 20).await {
            Ok((0, out)) => {
                let detail = format!("SSH / SFTP 连接正常 ({user}@{host}:{port})\n{}", out.trim());
                return Ok(Json(json!({ "ok": true, "detail": detail })));
            }
            ssh_res => {
                if let Ok((0, sftp_out)) = crate::upload::upload_files(&s, &auth.tenant_id, &id, &[], None).await {
                    let detail = format!("SFTP 文件传输可用（该账号未开放 SSH Shell 命令执行权限）\n{}", sftp_out.trim());
                    return Ok(Json(json!({ "ok": true, "detail": detail })));
                }
                let err_msg = match ssh_res {
                    Ok((_, out)) => out.chars().take(500).collect::<String>(),
                    Err(e) => e,
                };
                return Err(AppError::bad(format!("SSH / SFTP 连接失败: {err_msg}")));
            }
        }
    }
    let (code, out) = crate::upload::upload_files(&s, &auth.tenant_id, &id, &[], None).await.map_err(AppError::bad)?;
    if code == 0 { Ok(Json(json!({ "ok": true, "detail": out }))) }
    else { Err(AppError::bad(format!("连接失败: {}", out))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn auth(role: &str, username: &str) -> Auth {
        Auth { user_id: "u".into(), username: username.into(), tenant_id: "default".into(), role: role.into(), token: String::new(), is_script_token: false }
    }

    #[test]
    fn approval_permission_rules() {
        let list = vec!["alice".to_string()];
        assert!(can_approve_step(&auth("admin", "root"), &list), "管理员始终可审批");
        assert!(can_approve_step(&auth("member", "alice"), &list), "名单内成员可审批");
        assert!(!can_approve_step(&auth("member", "bob"), &list), "名单外成员不可审批");
        assert!(!can_approve_step(&auth("viewer", "alice"), &list), "只读成员即使点名也不可审批");
        assert!(!can_approve_step(&auth("member", "alice"), &[]), "未指定审批人时仅管理员可审批");
        assert!(can_approve_step(&auth("member", "bob"), &["role:member".to_string()]), "role:<角色> 匹配");
    }

    #[test]
    fn concurrency_key_and_mode_rules() {
        assert_eq!(normalize_concurrency_mode(None).unwrap(), "allow");
        assert_eq!(normalize_concurrency_mode(Some("cancel_previous")).unwrap(), "cancel_previous");
        assert_eq!(normalize_concurrency_mode(Some("queue_exclusive")).unwrap(), "queue_exclusive");
        assert!(normalize_concurrency_mode(Some("bogus")).is_err());

        assert_eq!(resolve_concurrency_key("p1", "", "main"), "pl:p1:main");
        assert_eq!(resolve_concurrency_key("p1", "deploy-${branch}", "prod"), "grp:deploy-prod");
        assert_eq!(resolve_concurrency_key("p1", "ci-${{ branch }}", "dev"), "grp:ci-dev");
    }
}
