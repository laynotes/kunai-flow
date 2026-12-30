use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::sync::{watch, RwLock};

use crate::{
    auth::Auth,
    call_logs::{new_mcp_trace_id, record_call, sanitize_detail, RecordCallInput},
    crypto, db,
    error::{ApiResult, AppError},
    routes::{evaluate_dry_run, load_pipeline_yaml_for_tenant, run_with_jobs, trigger_pipeline_run, DryRunReq},
    state::AppState,
};

const SUPPORTED_PROTOCOLS: &[&str] = &["2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const SESSION_IDLE_TTL_SECS: u64 = 1800;

static HEADER_SESSION_ID: HeaderName = HeaderName::from_static("mcp-session-id");
static HEADER_PROTOCOL_VERSION: HeaderName = HeaderName::from_static("mcp-protocol-version");
static HEADER_CLIENT_NAME: HeaderName = HeaderName::from_static("x-kun-client-name");

pub struct McpHttpSession {
    pub id: String,
    pub tenant_id: String,
    pub trace_id: String,
    pub client_name: String,
    pub protocol_version: String,
    pub created_at: String,
    pub last_seen_at: RwLock<String>,
    pub last_seen_instant: RwLock<Instant>,
    pub seq: AtomicI64,
    pub disconnect_tx: watch::Sender<bool>,
}

impl McpHttpSession {
    pub fn next_seq(&self) -> i64 {
        self.seq.fetch_add(1, Ordering::Relaxed) + 1
    }
}

pub struct McpServerHub {
    sessions: RwLock<HashMap<String, Arc<McpHttpSession>>>,
}

impl McpServerHub {
    pub fn new() -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
        }
    }

    async fn prune_expired(&self) {
        let now = Instant::now();
        let mut map = self.sessions.write().await;
        let mut expired = Vec::new();
        for (sid, sess) in map.iter() {
            let last = *sess.last_seen_instant.read().await;
            if now.duration_since(last).as_secs() >= SESSION_IDLE_TTL_SECS {
                expired.push(sid.clone());
            }
        }
        for sid in expired {
            if let Some(s) = map.remove(&sid) {
                let _ = s.disconnect_tx.send(true);
            }
        }
    }

    pub async fn create_session(
        &self,
        tenant_id: String,
        client_name: String,
        protocol_version: String,
    ) -> Arc<McpHttpSession> {
        self.prune_expired().await;
        let id = uuid::Uuid::new_v4().to_string();
        let trace_id = new_mcp_trace_id();
        let now_str = db::now_ts();
        let (tx, _) = watch::channel(false);
        let sess = Arc::new(McpHttpSession {
            id: id.clone(),
            tenant_id,
            trace_id,
            client_name,
            protocol_version,
            created_at: now_str.clone(),
            last_seen_at: RwLock::new(now_str),
            last_seen_instant: RwLock::new(Instant::now()),
            seq: AtomicI64::new(0),
            disconnect_tx: tx,
        });
        self.sessions.write().await.insert(id, sess.clone());
        sess
    }

    pub async fn get_and_touch(&self, tenant_id: &str, sid: &str) -> Option<Arc<McpHttpSession>> {
        let sess = self.sessions.read().await.get(sid).cloned()?;
        if sess.tenant_id != tenant_id {
            return None;
        }
        let elapsed = Instant::now().duration_since(*sess.last_seen_instant.read().await);
        if elapsed.as_secs() >= SESSION_IDLE_TTL_SECS {
            self.remove_session(tenant_id, sid).await;
            return None;
        }
        *sess.last_seen_instant.write().await = Instant::now();
        *sess.last_seen_at.write().await = db::now_ts();
        Some(sess)
    }

    pub async fn remove_session(&self, tenant_id: &str, sid: &str) -> Option<Arc<McpHttpSession>> {
        let mut map = self.sessions.write().await;
        if let Some(sess) = map.get(sid) {
            if sess.tenant_id != tenant_id {
                return None;
            }
        }
        let removed = map.remove(sid);
        if let Some(s) = &removed {
            let _ = s.disconnect_tx.send(true);
        }
        removed
    }

    pub async fn disconnect_tenant(&self, tenant_id: &str) -> usize {
        let mut map = self.sessions.write().await;
        let ids: Vec<String> = map
            .iter()
            .filter(|(_, s)| s.tenant_id == tenant_id)
            .map(|(id, _)| id.clone())
            .collect();
        let count = ids.len();
        for id in ids {
            if let Some(s) = map.remove(&id) {
                let _ = s.disconnect_tx.send(true);
            }
        }
        count
    }

    pub async fn list_sessions(&self, tenant_id: &str) -> Vec<Value> {
        self.prune_expired().await;
        let items: Vec<Arc<McpHttpSession>> = self
            .sessions
            .read()
            .await
            .values()
            .filter(|s| s.tenant_id == tenant_id)
            .cloned()
            .collect();
        let mut out = Vec::with_capacity(items.len());
        for s in items {
            let last_seen = s.last_seen_at.read().await.clone();
            out.push(json!({
                "id": s.id,
                "trace_id": s.trace_id,
                "client_name": s.client_name,
                "protocol_version": s.protocol_version,
                "created_at": s.created_at,
                "last_seen_at": last_seen,
            }));
        }
        out.sort_by(|a, b| {
            let ka = a["last_seen_at"].as_str().unwrap_or("");
            let kb = b["last_seen_at"].as_str().unwrap_or("");
            kb.cmp(ka)
        });
        out
    }

    pub async fn active_count(&self, tenant_id: &str) -> usize {
        self.prune_expired().await;
        self.sessions
            .read()
            .await
            .values()
            .filter(|s| s.tenant_id == tenant_id)
            .count()
    }
}

#[derive(Clone, Debug)]
struct McpConfig {
    tenant_id: String,
    enabled: bool,
    policy: String, // "readonly" | "standard"
    token_ciphertext: String,
    token_hint: String,
    project_scope: String, // "all" | "selected"
    allowed_project_ids: Vec<String>,
    origin_strict: bool,
    allowed_origins: Vec<String>,
    updated_at: String,
}

fn generate_mcp_token() -> String {
    let mut buf = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    format!("kf_mcp_{}", hex::encode(buf))
}

fn token_hint_of(token: &str) -> String {
    let tail = if token.len() >= 4 {
        &token[token.len() - 4..]
    } else {
        token
    };
    format!("kf_mcp_•••{tail}")
}

fn config_from_row(r: &sqlx::postgres::PgRow) -> McpConfig {
    let policy = match db::col_str(r, "policy").as_str() {
        "standard" => "standard".to_string(),
        _ => "readonly".to_string(),
    };
    let project_scope = match db::col_str(r, "project_scope").as_str() {
        "selected" => "selected".to_string(),
        _ => "all".to_string(),
    };
    let allowed_project_ids: Vec<String> =
        serde_json::from_str(&db::col_str(r, "allowed_project_ids_json")).unwrap_or_default();
    let allowed_origins: Vec<String> =
        serde_json::from_str(&db::col_str(r, "allowed_origins_json")).unwrap_or_default();
    McpConfig {
        tenant_id: db::col_str(r, "tenant_id"),
        enabled: db::col_i64(r, "enabled") != 0,
        policy,
        token_ciphertext: db::col_str(r, "token_ciphertext"),
        token_hint: db::col_str(r, "token_hint"),
        project_scope,
        allowed_project_ids,
        origin_strict: db::col_i64(r, "origin_strict") != 0,
        allowed_origins,
        updated_at: db::col_str(r, "updated_at"),
    }
}

async fn ensure_config_row(s: &Arc<AppState>, tenant_id: &str) -> Result<McpConfig, AppError> {
    if let Some(row) = sqlx::query("SELECT * FROM mcp_server_config WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await?
    {
        return Ok(config_from_row(&row));
    }
    let token = generate_mcp_token();
    let hash = crypto::sha256_hex(token.as_bytes());
    let ct = crypto::seal(&s.key, &token).map_err(AppError::internal)?;
    let hint = token_hint_of(&token);
    let now = db::now_ts();
    sqlx::query(
        "INSERT INTO mcp_server_config
         (tenant_id, enabled, policy, token_hash, token_ciphertext, token_hint, project_scope, allowed_project_ids_json, origin_strict, allowed_origins_json, updated_at)
         VALUES ($1, 0, 'readonly', $2, $3, $4, 'all', '[]', 1, '[]', $5)
         ON CONFLICT (tenant_id) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(&hash)
    .bind(&ct)
    .bind(&hint)
    .bind(&now)
    .execute(&s.db)
    .await?;
    let row = sqlx::query("SELECT * FROM mcp_server_config WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(&s.db)
        .await?;
    Ok(config_from_row(&row))
}

async fn authenticate_mcp_token(s: &Arc<AppState>, raw_token: &str) -> Option<McpConfig> {
    let tok = raw_token.trim();
    if tok.is_empty() || tok.len() > 256 {
        return None;
    }
    let hash = crypto::sha256_hex(tok.as_bytes());
    let row = sqlx::query("SELECT * FROM mcp_server_config WHERE token_hash = $1")
        .bind(&hash)
        .fetch_optional(&s.db)
        .await
        .ok()??;
    let cfg = config_from_row(&row);
    let plain = crypto::open(&s.key, &cfg.token_ciphertext).ok()?;
    if !crypto::ct_eq(tok, &plain) {
        return None;
    }
    Some(cfg)
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    if let Some(rest) = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")) {
        let t = rest.trim();
        if !t.is_empty() {
            return Some(t);
        }
    }
    None
}

fn extract_origin_host(origin: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = origin.split_once("://")?;
    let scheme_ok = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    if !scheme_ok {
        return None;
    }
    let authority = rest.split('/').next().unwrap_or(rest).trim();
    if authority.is_empty() {
        return None;
    }
    let host_only = if authority.starts_with('[') {
        if let Some(end) = authority.find(']') {
            &authority[..=end]
        } else {
            authority
        }
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    Some((authority, host_only))
}

pub fn is_origin_allowed(
    origin_header: Option<&str>,
    origin_strict: bool,
    allowed_origins: &[String],
    host_header: Option<&str>,
) -> bool {
    let Some(origin_raw) = origin_header.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if !origin_strict {
        return true;
    }
    let norm = origin_raw.trim_end_matches('/');
    for item in allowed_origins {
        let a = item.trim().trim_end_matches('/');
        if !a.is_empty() && norm.eq_ignore_ascii_case(a) {
            return true;
        }
    }
    let Some((authority, host_only)) = extract_origin_host(norm) else {
        return false;
    };
    if host_only.eq_ignore_ascii_case("localhost")
        || host_only == "127.0.0.1"
        || host_only == "[::1]"
    {
        return true;
    }
    if let Some(h) = host_header.map(str::trim).filter(|s| !s.is_empty()) {
        if authority.eq_ignore_ascii_case(h) {
            return true;
        }
    }
    false
}

fn check_project_allowed(project_scope: &str, allowed_project_ids: &[String], project_id: &str) -> bool {
    if project_scope != "selected" {
        return true;
    }
    allowed_project_ids.iter().any(|id| id == project_id)
}

fn negotiate_protocol(requested: Option<&str>) -> String {
    if let Some(r) = requested.map(str::trim) {
        if let Some(&matched) = SUPPORTED_PROTOCOLS.iter().find(|&&p| p == r) {
            return matched.to_string();
        }
    }
    DEFAULT_PROTOCOL_VERSION.to_string()
}

fn attach_mcp_headers(resp: &mut Response, session_id: Option<&str>, protocol_version: &str) {
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(protocol_version) {
        h.insert(HEADER_PROTOCOL_VERSION.clone(), v);
    }
    if let Some(sid) = session_id {
        if let Ok(v) = HeaderValue::from_str(sid) {
            h.insert(HEADER_SESSION_ID.clone(), v);
        }
    }
    h.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Mcp-Session-Id, MCP-Protocol-Version"),
    );
}

fn json_resp(status: StatusCode, body: Value, session_id: Option<&str>, protocol: &str) -> Response {
    let mut r = (status, Json(body)).into_response();
    attach_mcp_headers(&mut r, session_id, protocol);
    r
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn jsonrpc_err(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

fn extract_client_name(headers: &HeaderMap, query: &HashMap<String, String>, init_params: Option<&Value>) -> String {
    if let Some(c) = query.get("client").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return c.chars().take(64).collect();
    }
    if let Some(c) = headers.get(&HEADER_CLIENT_NAME).and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty()) {
        return c.chars().take(64).collect();
    }
    if let Some(c) = init_params
        .and_then(|p| p.get("clientInfo"))
        .and_then(|ci| ci.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return c.chars().take(64).collect();
    }
    "mcp-client".to_string()
}

pub fn build_tool_catalog(policy: &str) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "list_projects",
            "description": "列出当前 MCP 授权范围内的项目（不含 Webhook 密钥）",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "list_pipelines",
            "description": "列出授权范围内的流水线/工作流定义摘要",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "可选：按项目 ID 过滤" }
                }
            }
        }),
        json!({
            "name": "get_pipeline_yaml",
            "description": "获取指定流水线的完整工作流 YAML 与手动触发入参 Schema",
            "inputSchema": {
                "type": "object",
                "required": ["pipeline_id"],
                "properties": {
                    "pipeline_id": { "type": "string", "description": "流水线 ID" }
                }
            }
        }),
        json!({
            "name": "dry_run_workflow",
            "description": "对工作流 YAML 或已有流水线执行 Dry Run 静态预检（DAG 拓扑、条件语法与工具链校验）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "yaml": { "type": "string", "description": "待校验的 YAML 源码" },
                    "pipeline_id": { "type": "string", "description": "可选：已有流水线 ID（未传 yaml 时读取该流水线 YAML）" }
                }
            }
        }),
        json!({
            "name": "list_runs",
            "description": "查询授权范围内的工作流运行记录列表",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "可选：按项目 ID 过滤" },
                    "limit": { "type": "integer", "description": "返回条数（1-50，默认 20）" }
                }
            }
        }),
        json!({
            "name": "get_run",
            "description": "获取单次工作流运行详情及各 Job 构建状态",
            "inputSchema": {
                "type": "object",
                "required": ["run_id"],
                "properties": {
                    "run_id": { "type": "string", "description": "运行记录 ID" }
                }
            }
        }),
        json!({
            "name": "get_build_logs",
            "description": "读取指定 Job 构建的尾部日志（已脱敏）",
            "inputSchema": {
                "type": "object",
                "required": ["build_id"],
                "properties": {
                    "build_id": { "type": "string", "description": "构建 ID" },
                    "tail": { "type": "integer", "description": "尾部行数（1-1000，默认 200）" }
                }
            }
        }),
        json!({
            "name": "list_servers",
            "description": "列出远程部署/执行服务器基本信息（不含密码或私钥）",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "list_agents",
            "description": "列出跨平台探针节点状态、实时主机指标、标签与预授权插件动作（不含令牌哈希）",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "list_monitors",
            "description": "列出持续拨测监控项状态、近期延迟与 24h 可用率（受项目授权范围限制）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "可选：按项目 ID 过滤" }
                }
            }
        }),
        json!({
            "name": "diagnose_build",
            "description": "获取构建失败的 AI 根因诊断（只读模式仅返回已缓存结果；标准模式支持按需触发诊断）",
            "inputSchema": {
                "type": "object",
                "required": ["build_id"],
                "properties": {
                    "build_id": { "type": "string", "description": "构建 ID" },
                    "force": { "type": "boolean", "description": "可选：标准策略下是否强制重新诊断" }
                }
            }
        }),
    ];
    if policy == "standard" {
        tools.push(json!({
            "name": "check_monitor",
            "description": "立即执行一次指定的持续拨测监控探测（仅标准策略开放）",
            "inputSchema": {
                "type": "object",
                "required": ["monitor_id"],
                "properties": {
                    "monitor_id": { "type": "string", "description": "监控项 ID" }
                }
            }
        }));
        tools.push(json!({
            "name": "trigger_pipeline",
            "description": "触发指定流水线运行（仅标准策略开放，受项目授权范围限制）",
            "inputSchema": {
                "type": "object",
                "required": ["pipeline_id"],
                "properties": {
                    "pipeline_id": { "type": "string", "description": "流水线 ID" },
                    "branch": { "type": "string", "description": "可选：目标分支名（默认项目默认分支）" },
                    "params": { "type": "object", "description": "可选：workflow_dispatch 输入参数键值" }
                }
            }
        }));
    }
    tools
}

fn tool_ok_payload(data: Value) -> Value {
    let text = serde_json::to_string_pretty(&data).unwrap_or_else(|_| data.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": data,
        "isError": false
    })
}

fn tool_err_payload(msg: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": msg.into() }],
        "isError": true
    })
}

async fn query_sanitized_projects(s: &Arc<AppState>, cfg: &McpConfig) -> Result<Vec<Value>, String> {
    let rows = sqlx::query(
        "SELECT id, name, repo_url, local_dir, default_branch, note, created_at FROM project WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(&cfg.tenant_id)
    .fetch_all(&s.db)
    .await
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in &rows {
        let pid = db::col_str(r, "id");
        if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &pid) {
            continue;
        }
        out.push(json!({
            "id": pid,
            "name": db::col_str(r, "name"),
            "repo_url": db::col_str(r, "repo_url"),
            "local_dir": db::col_str(r, "local_dir"),
            "default_branch": db::col_str(r, "default_branch"),
            "note": db::col_str(r, "note"),
            "created_at": db::col_str(r, "created_at"),
        }));
    }
    Ok(out)
}

async fn query_sanitized_pipelines(
    s: &Arc<AppState>,
    cfg: &McpConfig,
    project_filter: Option<&str>,
) -> Result<Vec<Value>, String> {
    let rows = sqlx::query(
        "SELECT id, project_id, name, trigger_kind, target_kind, repo_workflow_path, enabled, created_at FROM pipeline WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(&cfg.tenant_id)
    .fetch_all(&s.db)
    .await
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in &rows {
        let pid = db::col_str(r, "project_id");
        if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &pid) {
            continue;
        }
        if let Some(pf) = project_filter.filter(|v| !v.is_empty()) {
            if pid != pf {
                continue;
            }
        }
        out.push(json!({
            "id": db::col_str(r, "id"),
            "project_id": pid,
            "name": db::col_str(r, "name"),
            "trigger_kind": db::col_str(r, "trigger_kind"),
            "target_kind": db::col_str(r, "target_kind"),
            "repo_workflow_path": db::col_str(r, "repo_workflow_path"),
            "enabled": db::col_i64(r, "enabled") != 0,
            "created_at": db::col_str(r, "created_at"),
        }));
    }
    Ok(out)
}

async fn query_sanitized_agents(s: &Arc<AppState>, tenant_id: &str) -> Result<Vec<Value>, String> {
    let rows = sqlx::query(
        "SELECT id, name, status, os, arch, hostname, labels_json, security_mode, max_concurrency, capabilities_json, metrics_json, last_heartbeat_at FROM agent WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in &rows {
        let id = db::col_str(r, "id");
        let online = s.agents.is_online(&id).await;
        let labels: Vec<String> = serde_json::from_str(&db::col_str(r, "labels_json")).unwrap_or_default();
        let plugin_actions: Vec<String> = if let Some(caps) = s.agents.get_capabilities(&id).await {
            caps.plugins
                .into_iter()
                .flat_map(|p| p.actions.into_iter().map(|a| a.id))
                .collect()
        } else {
            let db_caps: Value = serde_json::from_str(&db::col_str(r, "capabilities_json")).unwrap_or(json!({}));
            db_caps
                .get("plugins")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .flat_map(|p| {
                            p.get("actions")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|a| a.get("id").and_then(Value::as_str).map(String::from))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let live_metrics = s.agents.get_metrics(&id).await.and_then(|m| serde_json::to_value(m).ok());
        let db_metrics: Value = serde_json::from_str(&db::col_str(r, "metrics_json")).unwrap_or(json!({}));
        let metrics_val = live_metrics.unwrap_or_else(|| {
            if db_metrics.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
                db_metrics
            } else {
                Value::Null
            }
        });
        out.push(json!({
            "id": id,
            "name": db::col_str(r, "name"),
            "status": if online { "online" } else { "offline" },
            "online": online,
            "os": db::col_str(r, "os"),
            "arch": db::col_str(r, "arch"),
            "hostname": db::col_str(r, "hostname"),
            "labels": labels,
            "security_mode": db::col_str(r, "security_mode"),
            "max_concurrency": db::col_i64(r, "max_concurrency"),
            "plugin_actions": plugin_actions,
            "metrics": metrics_val,
            "last_heartbeat_at": db::col_str(r, "last_heartbeat_at"),
        }));
    }
    Ok(out)
}

async fn execute_tool(
    s: &Arc<AppState>,
    cfg: &McpConfig,
    client_name: &str,
    name: &str,
    args: &Value,
) -> (Value, &'static str, String, String) {
    // 返回: (mcp_result_payload, call_log_status, summary, ref_run_id)
    match name {
        "list_projects" => match query_sanitized_projects(s, cfg).await {
            Ok(list) => {
                let cnt = list.len();
                (tool_ok_payload(json!({ "projects": list })), "success", format!("返回 {cnt} 个项目"), String::new())
            }
            Err(e) => (tool_err_payload(e.clone()), "failure", e, String::new()),
        },
        "list_pipelines" => {
            let pf = args.get("project_id").and_then(Value::as_str).map(str::trim);
            if let Some(pid) = pf.filter(|v| !v.is_empty()) {
                if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, pid) {
                    let msg = format!("SCOPE_DENIED: 项目 {pid} 不在当前 MCP 授权范围内");
                    return (tool_err_payload(msg.clone()), "denied", msg, String::new());
                }
            }
            match query_sanitized_pipelines(s, cfg, pf).await {
                Ok(list) => {
                    let cnt = list.len();
                    (tool_ok_payload(json!({ "pipelines": list })), "success", format!("返回 {cnt} 条流水线"), String::new())
                }
                Err(e) => (tool_err_payload(e.clone()), "failure", e, String::new()),
            }
        }
        "get_pipeline_yaml" => {
            let Some(pid) = args.get("pipeline_id").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) else {
                let msg = "缺少必填参数 pipeline_id".to_string();
                return (tool_err_payload(msg.clone()), "failure", msg, String::new());
            };
            match load_pipeline_yaml_for_tenant(s, &cfg.tenant_id, pid).await {
                Ok(val) => {
                    let proj_id = val.get("project_id").and_then(Value::as_str).unwrap_or("");
                    if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, proj_id) {
                        let msg = "SCOPE_DENIED: 目标流水线所属项目不在 MCP 授权范围内".to_string();
                        return (tool_err_payload(msg.clone()), "denied", msg, String::new());
                    }
                    let ylen = val.get("content").and_then(Value::as_str).map(|c| c.chars().count()).unwrap_or(0);
                    (tool_ok_payload(val), "success", format!("读取流水线 YAML（{ylen} 字符）"), String::new())
                }
                Err(e) => (tool_err_payload(e.msg.clone()), "failure", e.msg, String::new()),
            }
        }
        "dry_run_workflow" => {
            let mut yaml_text = args.get("yaml").and_then(Value::as_str).map(str::to_string).unwrap_or_default();
            if yaml_text.trim().is_empty() {
                if let Some(pid) = args.get("pipeline_id").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
                    match load_pipeline_yaml_for_tenant(s, &cfg.tenant_id, pid).await {
                        Ok(val) => {
                            let proj_id = val.get("project_id").and_then(Value::as_str).unwrap_or("");
                            if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, proj_id) {
                                let msg = "SCOPE_DENIED: 目标流水线所属项目不在 MCP 授权范围内".to_string();
                                return (tool_err_payload(msg.clone()), "denied", msg, String::new());
                            }
                            yaml_text = val.get("content").and_then(Value::as_str).unwrap_or("").to_string();
                        }
                        Err(e) => return (tool_err_payload(e.msg.clone()), "failure", e.msg, String::new()),
                    }
                }
            }
            if yaml_text.trim().is_empty() {
                let msg = "请提供 yaml 或有效的 pipeline_id".to_string();
                return (tool_err_payload(msg.clone()), "failure", msg, String::new());
            }
            match evaluate_dry_run(s, &cfg.tenant_id, DryRunReq { yaml: Some(yaml_text), ..Default::default() }).await {
                Ok(report) => {
                    let ok = report.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    let ec = report.get("errors").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    let wc = report.get("warnings").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    let sum = if ok { format!("预检通过（{wc} 警告）") } else { format!("预检未通过（{ec} 错误，{wc} 警告）") };
                    (tool_ok_payload(report), if ok { "success" } else { "failure" }, sum, String::new())
                }
                Err(e) => (tool_err_payload(e.msg.clone()), "failure", e.msg, String::new()),
            }
        }
        "list_runs" => {
            let pf = args.get("project_id").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if !pf.is_empty() && !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, pf) {
                let msg = format!("SCOPE_DENIED: 项目 {pf} 不在当前 MCP 授权范围内");
                return (tool_err_payload(msg.clone()), "denied", msg, String::new());
            }
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(20).clamp(1, 50);
            let rows = if pf.is_empty() {
                sqlx::query("SELECT id, pipeline_id, pipeline_name_snap, project_id, project_name_snap, branch, status, trigger_by, job_count, created_at, started_at, finished_at FROM workflow_run WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT $2")
                    .bind(&cfg.tenant_id)
                    .bind(limit.saturating_mul(2).min(100))
                    .fetch_all(&s.db)
                    .await
            } else {
                sqlx::query("SELECT id, pipeline_id, pipeline_name_snap, project_id, project_name_snap, branch, status, trigger_by, job_count, created_at, started_at, finished_at FROM workflow_run WHERE tenant_id = $1 AND project_id = $2 ORDER BY created_at DESC LIMIT $3")
                    .bind(&cfg.tenant_id)
                    .bind(pf)
                    .bind(limit)
                    .fetch_all(&s.db)
                    .await
            };
            match rows {
                Ok(list) => {
                    let mut out = Vec::new();
                    for r in &list {
                        let proj_id = db::col_str(r, "project_id");
                        if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &proj_id) {
                            continue;
                        }
                        out.push(json!({
                            "id": db::col_str(r, "id"),
                            "pipeline_id": db::col_str(r, "pipeline_id"),
                            "pipeline_name": db::col_str(r, "pipeline_name_snap"),
                            "project_id": proj_id,
                            "project_name": db::col_str(r, "project_name_snap"),
                            "branch": db::col_str(r, "branch"),
                            "status": db::col_str(r, "status"),
                            "trigger_by": db::col_str(r, "trigger_by"),
                            "job_count": db::col_i64(r, "job_count"),
                            "created_at": db::col_str(r, "created_at"),
                            "started_at": db::col_str(r, "started_at"),
                            "finished_at": db::col_str(r, "finished_at"),
                        }));
                        if out.len() >= limit as usize {
                            break;
                        }
                    }
                    let cnt = out.len();
                    (tool_ok_payload(json!({ "runs": out })), "success", format!("返回 {cnt} 条运行记录"), String::new())
                }
                Err(e) => (tool_err_payload(e.to_string()), "failure", e.to_string(), String::new()),
            }
        }
        "get_run" => {
            let Some(rid) = args.get("run_id").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) else {
                let msg = "缺少必填参数 run_id".to_string();
                return (tool_err_payload(msg.clone()), "failure", msg, String::new());
            };
            match sqlx::query("SELECT * FROM workflow_run WHERE id = $1 AND tenant_id = $2")
                .bind(rid)
                .bind(&cfg.tenant_id)
                .fetch_optional(&s.db)
                .await
            {
                Ok(Some(r)) => {
                    let proj_id = db::col_str(&r, "project_id");
                    if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &proj_id) {
                        let msg = "SCOPE_DENIED: 运行记录所属项目不在 MCP 授权范围内".to_string();
                        return (tool_err_payload(msg.clone()), "denied", msg, String::new());
                    }
                    let detail = run_with_jobs(s, &r).await;
                    let st = detail.get("status").and_then(Value::as_str).unwrap_or("unknown").to_string();
                    (tool_ok_payload(detail), "success", format!("查询运行 {rid}（{st}）"), rid.to_string())
                }
                Ok(None) => {
                    let msg = "运行记录不存在".to_string();
                    (tool_err_payload(msg.clone()), "failure", msg, String::new())
                }
                Err(e) => (tool_err_payload(e.to_string()), "failure", e.to_string(), String::new()),
            }
        }
        "get_build_logs" => {
            let Some(bid) = args.get("build_id").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) else {
                let msg = "缺少必填参数 build_id".to_string();
                return (tool_err_payload(msg.clone()), "failure", msg, String::new());
            };
            let tail = args.get("tail").and_then(Value::as_i64).unwrap_or(200).clamp(1, 1000);
            let brow = sqlx::query("SELECT id, project_id, run_id, status FROM build WHERE id = $1 AND tenant_id = $2")
                .bind(bid)
                .bind(&cfg.tenant_id)
                .fetch_optional(&s.db)
                .await;
            let b = match brow {
                Ok(Some(b)) => b,
                Ok(None) => return (tool_err_payload("构建不存在"), "failure", "构建不存在".into(), String::new()),
                Err(e) => return (tool_err_payload(e.to_string()), "failure", e.to_string(), String::new()),
            };
            let proj_id = db::col_str(&b, "project_id");
            if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &proj_id) {
                let msg = "SCOPE_DENIED: 构建所属项目不在 MCP 授权范围内".to_string();
                return (tool_err_payload(msg.clone()), "denied", msg, String::new());
            }
            let run_id = db::col_str(&b, "run_id");
            let status_str = db::col_str(&b, "status");
            match sqlx::query(
                "SELECT seq, ts, stream, step_name, line FROM (
                   SELECT seq, ts, stream, step_name, line FROM build_log
                   WHERE build_id = $1 ORDER BY seq DESC LIMIT $2
                 ) sub ORDER BY seq ASC",
            )
            .bind(bid)
            .bind(tail)
            .fetch_all(&s.db)
            .await
            {
                Ok(lrows) => {
                    let lines: Vec<Value> = lrows
                        .iter()
                        .map(|r| {
                            json!({
                                "seq": db::col_i64(r, "seq"),
                                "ts": db::col_str(r, "ts"),
                                "stream": db::col_str(r, "stream"),
                                "step_name": db::col_str(r, "step_name"),
                                "line": sanitize_detail(&db::col_str(r, "line"), 2000),
                            })
                        })
                        .collect();
                    let cnt = lines.len();
                    (
                        tool_ok_payload(json!({ "build_id": bid, "run_id": run_id, "status": status_str, "lines": lines })),
                        "success",
                        format!("返回 {cnt} 行构建日志"),
                        run_id,
                    )
                }
                Err(e) => (tool_err_payload(e.to_string()), "failure", e.to_string(), run_id),
            }
        }
        "list_servers" => {
            match sqlx::query("SELECT id, name, protocol, host, port, username, remote_dir FROM server WHERE tenant_id = $1 ORDER BY created_at DESC")
                .bind(&cfg.tenant_id)
                .fetch_all(&s.db)
                .await
            {
                Ok(rows) => {
                    let servers: Vec<Value> = rows
                        .iter()
                        .map(|r| {
                            json!({
                                "id": db::col_str(r, "id"),
                                "name": db::col_str(r, "name"),
                                "protocol": db::col_str(r, "protocol"),
                                "host": db::col_str(r, "host"),
                                "port": db::col_i64(r, "port"),
                                "username": db::col_str(r, "username"),
                                "remote_dir": db::col_str(r, "remote_dir"),
                            })
                        })
                        .collect();
                    let cnt = servers.len();
                    (tool_ok_payload(json!({ "servers": servers })), "success", format!("返回 {cnt} 台服务器"), String::new())
                }
                Err(e) => (tool_err_payload(e.to_string()), "failure", e.to_string(), String::new()),
            }
        }
        "list_agents" => match query_sanitized_agents(s, &cfg.tenant_id).await {
            Ok(list) => {
                let cnt = list.len();
                (tool_ok_payload(json!({ "agents": list })), "success", format!("返回 {cnt} 个探针"), String::new())
            }
            Err(e) => (tool_err_payload(e.clone()), "failure", e, String::new()),
        },
        "list_monitors" => {
            let project_filter = args.get("project_id").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let rows = match sqlx::query(
                "SELECT m.*, p.name AS project_name, e.name AS env_name \
                 FROM monitor_target m \
                 LEFT JOIN project p ON p.id = m.project_id \
                 LEFT JOIN environment e ON e.id = m.environment_id \
                 WHERE m.tenant_id = $1 ORDER BY m.created_at DESC",
            )
            .bind(&cfg.tenant_id)
            .fetch_all(&s.db)
            .await
            {
                Ok(r) => r,
                Err(e) => return (tool_err_payload(e.to_string()), "failure", e.to_string(), String::new()),
            };
            let cutoff = (chrono::Utc::now() - chrono::Duration::hours(24))
                .format("%Y-%m-%d %H:%M:%S%.3f")
                .to_string();
            let uptime_rows = sqlx::query(
                "SELECT monitor_id, COUNT(*)::BIGINT AS total, \
                 SUM(CASE WHEN ok = 1 THEN 1 ELSE 0 END)::BIGINT AS ok_cnt \
                 FROM monitor_check WHERE tenant_id = $1 AND checked_at >= $2 GROUP BY monitor_id",
            )
            .bind(&cfg.tenant_id)
            .bind(&cutoff)
            .fetch_all(&s.db)
            .await
            .unwrap_or_default();
            let mut uptime_map: HashMap<String, f64> = HashMap::new();
            for ur in &uptime_rows {
                let total = db::col_i64(ur, "total");
                let ok_cnt = db::col_i64(ur, "ok_cnt");
                if total > 0 {
                    uptime_map.insert(db::col_str(ur, "monitor_id"), ((ok_cnt as f64 / total as f64) * 10000.0).round() / 100.0);
                }
            }
            let mut monitors = Vec::new();
            for r in &rows {
                let pid = db::col_str(r, "project_id");
                if cfg.project_scope == "selected" && !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &pid) {
                    continue;
                }
                if !project_filter.is_empty() && pid != project_filter {
                    continue;
                }
                let mid = db::col_str(r, "id");
                monitors.push(json!({
                    "id": mid,
                    "name": db::col_str(r, "name"),
                    "kind": db::col_str(r, "kind"),
                    "target": db::col_str(r, "target"),
                    "status": db::col_str(r, "status"),
                    "enabled": db::col_i64(r, "enabled") != 0,
                    "last_latency_ms": db::col_i64(r, "last_latency_ms"),
                    "last_status_code": db::col_i64(r, "last_status_code"),
                    "last_error": db::col_str(r, "last_error"),
                    "last_checked_at": db::col_str(r, "last_checked_at"),
                    "uptime_24h": uptime_map.get(&mid).copied(),
                    "project_id": pid,
                    "project_name": db::col_opt(r, "project_name").unwrap_or_default(),
                    "env_name": db::col_opt(r, "env_name").unwrap_or_default(),
                }));
            }
            let cnt = monitors.len();
            (tool_ok_payload(json!({ "monitors": monitors })), "success", format!("返回 {cnt} 个拨测监控项"), String::new())
        }
        "check_monitor" => {
            if cfg.policy != "standard" {
                let msg = "POLICY_DENIED: 当前 MCP 策略为「只读模式」，未开放 check_monitor 主动拨测权限".to_string();
                return (tool_err_payload(msg.clone()), "denied", msg, String::new());
            }
            let Some(mid) = args.get("monitor_id").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) else {
                let msg = "缺少必填参数 monitor_id".to_string();
                return (tool_err_payload(msg.clone()), "failure", msg, String::new());
            };
            let row = match sqlx::query("SELECT * FROM monitor_target WHERE id = $1 AND tenant_id = $2")
                .bind(mid)
                .bind(&cfg.tenant_id)
                .fetch_optional(&s.db)
                .await
            {
                Ok(Some(r)) => r,
                Ok(None) => return (tool_err_payload("监控项不存在"), "failure", "监控项不存在".into(), String::new()),
                Err(e) => return (tool_err_payload(e.to_string()), "failure", e.to_string(), String::new()),
            };
            let pid = db::col_str(&row, "project_id");
            if cfg.project_scope == "selected" && !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &pid) {
                let msg = "SCOPE_DENIED: 目标监控项所属项目不在 MCP 授权范围内".to_string();
                return (tool_err_payload(msg.clone()), "denied", msg, String::new());
            }
            let (outcome, next_status, next_fails, checked_at) = crate::monitor::execute_monitor_check(s, &row).await;
            let data = json!({
                "monitor_id": mid,
                "ok": outcome.ok,
                "status": next_status,
                "consecutive_fails": next_fails,
                "status_code": outcome.status_code,
                "latency_ms": outcome.latency_ms,
                "error": outcome.error,
                "checked_at": checked_at,
            });
            (
                tool_ok_payload(data),
                "success",
                format!("拨测完成 status={next_status} latency={}ms", outcome.latency_ms),
                String::new(),
            )
        }
        "diagnose_build" => {
            let Some(bid) = args.get("build_id").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) else {
                let msg = "缺少必填参数 build_id".to_string();
                return (tool_err_payload(msg.clone()), "failure", msg, String::new());
            };
            let brow = match sqlx::query("SELECT project_id, run_id FROM build WHERE id = $1 AND tenant_id = $2")
                .bind(bid)
                .bind(&cfg.tenant_id)
                .fetch_optional(&s.db)
                .await
            {
                Ok(Some(r)) => r,
                Ok(None) => return (tool_err_payload("构建不存在"), "failure", "构建不存在".into(), String::new()),
                Err(e) => return (tool_err_payload(e.to_string()), "failure", e.to_string(), String::new()),
            };
            let pid = db::col_str(&brow, "project_id");
            let run_id = db::col_str(&brow, "run_id");
            if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &pid) {
                let msg = "SCOPE_DENIED: 目标构建所属项目不在 MCP 授权范围内".to_string();
                return (tool_err_payload(msg.clone()), "denied", msg, String::new());
            }
            if cfg.policy != "standard" {
                let cached = sqlx::query("SELECT * FROM build_diagnosis WHERE build_id = $1 AND tenant_id = $2")
                    .bind(bid)
                    .bind(&cfg.tenant_id)
                    .fetch_optional(&s.db)
                    .await
                    .ok()
                    .flatten();
                let Some(row) = cached else {
                    let msg = "当前为只读模式且该构建暂无缓存诊断结果；请切换至标准策略或先在控制台点击 AI 诊断".to_string();
                    return (tool_err_payload(msg.clone()), "denied", msg, run_id);
                };
                let diag = json!({
                    "build_id": db::col_str(&row, "build_id"),
                    "trace_id": db::col_str(&row, "trace_id"),
                    "model": db::col_str(&row, "model"),
                    "category": db::col_str(&row, "category"),
                    "summary": db::col_str(&row, "summary"),
                    "root_cause": db::col_str(&row, "root_cause"),
                    "suggestions": serde_json::from_str::<Value>(&db::col_str(&row, "suggestions_json")).unwrap_or(json!([])),
                    "created_at": db::col_str(&row, "created_at"),
                });
                return (tool_ok_payload(json!({ "diagnosis": diag, "cached": true })), "success", "返回缓存根因诊断".into(), run_id);
            }
            let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
            let actor = format!("mcp:{client_name}");
            match crate::ai::run_build_diagnosis(s, &cfg.tenant_id, bid, force, &actor, true).await {
                Ok((diag, cached)) => (
                    tool_ok_payload(json!({ "diagnosis": diag, "cached": cached })),
                    "success",
                    if cached { "返回缓存根因诊断".into() } else { "已完成 AI 根因诊断".into() },
                    run_id,
                ),
                Err(e) => (tool_err_payload(e.msg.clone()), "failure", e.msg, run_id),
            }
        }
        "trigger_pipeline" => {
            if cfg.policy != "standard" {
                let msg = "POLICY_DENIED: 当前 MCP 策略为「只读模式」，未开放 trigger_pipeline 触发权限".to_string();
                return (tool_err_payload(msg.clone()), "denied", msg, String::new());
            }
            let Some(pid) = args.get("pipeline_id").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) else {
                let msg = "缺少必填参数 pipeline_id".to_string();
                return (tool_err_payload(msg.clone()), "failure", msg, String::new());
            };
            let row = match sqlx::query(
                "SELECT p.*, pr.default_branch, pr.name AS project_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2",
            )
            .bind(pid)
            .bind(&cfg.tenant_id)
            .fetch_optional(&s.db)
            .await
            {
                Ok(Some(r)) => r,
                Ok(None) => return (tool_err_payload("流水线不存在"), "failure", "流水线不存在".into(), String::new()),
                Err(e) => return (tool_err_payload(e.to_string()), "failure", e.to_string(), String::new()),
            };
            let proj_id = db::col_str(&row, "project_id");
            if !check_project_allowed(&cfg.project_scope, &cfg.allowed_project_ids, &proj_id) {
                let msg = "SCOPE_DENIED: 目标流水线所属项目不在 MCP 授权范围内".to_string();
                return (tool_err_payload(msg.clone()), "denied", msg, String::new());
            }
            let branch = args.get("branch").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
            let raw_params = args.get("params").cloned().unwrap_or_else(|| json!({}));
            let actor = format!("mcp:{client_name}");
            match trigger_pipeline_run(s, &cfg.tenant_id, &row, branch, "", &actor, &raw_params, true).await {
                Ok((run_id, build_ids)) => {
                    let eff_branch = branch
                        .map(str::to_string)
                        .unwrap_or_else(|| db::col_str(&row, "default_branch"));
                    db::audit(
                        &s.db,
                        &cfg.tenant_id,
                        &actor,
                        "mcp.trigger_pipeline",
                        "pipeline",
                        pid,
                        "ok",
                        &format!("run_id={run_id}, branch={eff_branch}"),
                    )
                    .await;
                    (
                        tool_ok_payload(json!({ "run_id": run_id, "build_ids": build_ids, "branch": eff_branch })),
                        "success",
                        format!("已触发流水线（branch={eff_branch}，{} 个 Job）", build_ids.len()),
                        run_id,
                    )
                }
                Err(e) => (tool_err_payload(e.msg.clone()), "failure", e.msg, String::new()),
            }
        }
        other => {
            let msg = format!("TOOL_NOT_ALLOWED: 工具「{other}」不存在或不在安全白名单内");
            (tool_err_payload(msg.clone()), "denied", msg, String::new())
        }
    }
}

async fn read_resource(s: &Arc<AppState>, cfg: &McpConfig, uri: &str) -> Result<Value, String> {
    let data = match uri {
        "kunaiflow://projects" => json!({ "projects": query_sanitized_projects(s, cfg).await? }),
        "kunaiflow://pipelines" => json!({ "pipelines": query_sanitized_pipelines(s, cfg, None).await? }),
        "kunaiflow://agents" => json!({ "agents": query_sanitized_agents(s, &cfg.tenant_id).await? }),
        _ => return Err(format!("未知资源 URI: {uri}")),
    };
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": "application/json",
            "text": serde_json::to_string_pretty(&data).unwrap_or_else(|_| data.to_string())
        }]
    }))
}

async fn guard_mcp_request(
    s: &Arc<AppState>,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    action_fallback: &str,
) -> Result<(McpConfig, String), Response> {
    let client_hint = extract_client_name(headers, query, None);
    let Some(token) = extract_bearer(headers) else {
        record_call(s, RecordCallInput {
            tenant_id: "default".into(),
            kind: "mcp",
            direction: "inbound",
            client: client_hint,
            actor: "anonymous".into(),
            target: "kunaiflow-mcp".into(),
            action: "HTTP_401_TOKEN".into(),
            transport: "streamable-http".into(),
            status: "denied",
            summary: format!("缺少 Bearer Token（{action_fallback}）"),
            ..Default::default()
        }).await;
        let mut resp = (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"kunaiflow-mcp\""))],
            Json(json!({ "error": "HTTP_401_TOKEN: 缺少有效的 Bearer Token" })),
        )
            .into_response();
        attach_mcp_headers(&mut resp, None, DEFAULT_PROTOCOL_VERSION);
        return Err(resp);
    };
    let Some(cfg) = authenticate_mcp_token(s, token).await else {
        record_call(s, RecordCallInput {
            tenant_id: "default".into(),
            kind: "mcp",
            direction: "inbound",
            client: client_hint,
            actor: "anonymous".into(),
            target: "kunaiflow-mcp".into(),
            action: "HTTP_401_TOKEN".into(),
            transport: "streamable-http".into(),
            status: "denied",
            summary: format!("Bearer Token 无效或已轮换（{action_fallback}）"),
            ..Default::default()
        }).await;
        let mut resp = (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"kunaiflow-mcp\""))],
            Json(json!({ "error": "HTTP_401_TOKEN: Bearer Token 无效或已失效" })),
        )
            .into_response();
        attach_mcp_headers(&mut resp, None, DEFAULT_PROTOCOL_VERSION);
        return Err(resp);
    };
    if !cfg.enabled {
        record_call(s, RecordCallInput {
            tenant_id: cfg.tenant_id.clone(),
            kind: "mcp",
            direction: "inbound",
            client: client_hint,
            actor: "mcp".into(),
            target: "kunaiflow-mcp".into(),
            action: "MCP_DISABLED".into(),
            transport: "streamable-http".into(),
            status: "denied",
            summary: "MCP 服务当前处于关闭状态".into(),
            ..Default::default()
        }).await;
        return Err(json_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "MCP_DISABLED: 请先在「AI 与 MCP 中心」启用 MCP 服务" }),
            None,
            DEFAULT_PROTOCOL_VERSION,
        ));
    }
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    if !is_origin_allowed(origin, cfg.origin_strict, &cfg.allowed_origins, host) {
        let origin_str = origin.unwrap_or("");
        record_call(s, RecordCallInput {
            tenant_id: cfg.tenant_id.clone(),
            kind: "mcp",
            direction: "inbound",
            client: client_hint,
            actor: "mcp".into(),
            target: "kunaiflow-mcp".into(),
            action: "HTTP_403_ORIGIN".into(),
            transport: "streamable-http".into(),
            status: "denied",
            summary: format!("拒绝未授权 Origin: {origin_str}"),
            request_detail: format!("Origin: {origin_str}\nHost: {}", host.unwrap_or("")),
            ..Default::default()
        }).await;
        return Err(json_resp(
            StatusCode::FORBIDDEN,
            json!({ "error": format!("HTTP_403_ORIGIN: Origin {origin_str} 不在允许列表") }),
            None,
            DEFAULT_PROTOCOL_VERSION,
        ));
    }
    Ok((cfg, client_hint))
}

pub async fn handle_mcp_options() -> Response {
    let mut r = StatusCode::NO_CONTENT.into_response();
    let h = r.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, DELETE, OPTIONS"));
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version, X-Kun-Client-Name"),
    );
    h.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Mcp-Session-Id, MCP-Protocol-Version"),
    );
    r
}

pub async fn handle_mcp_post(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    let method = body.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let id_val = body.get("id").cloned();
    let params = body.get("params").cloned().unwrap_or_else(|| json!({}));

    let (cfg, header_client) = match guard_mcp_request(&s, &headers, &query, &method).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    if method == "initialize" {
        let started = Instant::now();
        let req_proto = params.get("protocolVersion").and_then(Value::as_str);
        let negotiated = negotiate_protocol(req_proto);
        let client_name = if header_client != "mcp-client" {
            header_client
        } else {
            extract_client_name(&headers, &query, Some(&params))
        };
        let sess = s
            .mcp_server
            .create_session(cfg.tenant_id.clone(), client_name.clone(), negotiated.clone())
            .await;
        let result = json!({
            "protocolVersion": negotiated,
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "subscribe": false, "listChanged": false }
            },
            "serverInfo": {
                "name": "kunaiflow-mcp",
                "version": env!("CARGO_PKG_VERSION")
            }
        });
        record_call(&s, RecordCallInput {
            tenant_id: cfg.tenant_id.clone(),
            kind: "mcp",
            trace_id: sess.trace_id.clone(),
            seq: sess.next_seq(),
            direction: "inbound",
            client: client_name,
            actor: format!("policy:{}", cfg.policy),
            target: "kunaiflow-mcp".into(),
            action: "initialize".into(),
            transport: "streamable-http".into(),
            status: "success",
            duration_ms: started.elapsed().as_millis() as i64,
            summary: format!("握手成功（protocol={negotiated}, policy={}）", cfg.policy),
            request_detail: params.to_string(),
            response_detail: result.to_string(),
            ..Default::default()
        }).await;
        return json_resp(
            StatusCode::OK,
            jsonrpc_ok(id_val.unwrap_or(Value::Null), result),
            Some(&sess.id),
            &negotiated,
        );
    }

    // 通知类消息直接返回 202 Accepted
    if method.starts_with("notifications/") {
        let sid_opt = headers.get(&HEADER_SESSION_ID).and_then(|v| v.to_str().ok()).map(str::trim);
        if let Some(sid) = sid_opt {
            let _ = s.mcp_server.get_and_touch(&cfg.tenant_id, sid).await;
        }
        let mut r = StatusCode::ACCEPTED.into_response();
        attach_mcp_headers(&mut r, sid_opt, DEFAULT_PROTOCOL_VERSION);
        return r;
    }

    if method == "ping" {
        let sid_opt = headers.get(&HEADER_SESSION_ID).and_then(|v| v.to_str().ok()).map(str::trim);
        return json_resp(StatusCode::OK, jsonrpc_ok(id_val.unwrap_or(Value::Null), json!({})), sid_opt, DEFAULT_PROTOCOL_VERSION);
    }

    // 其余方法要求有效的 Mcp-Session-Id
    let Some(sid) = headers
        .get(&HEADER_SESSION_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return json_resp(
            StatusCode::BAD_REQUEST,
            jsonrpc_err(id_val.unwrap_or(Value::Null), -32000, "缺少 Mcp-Session-Id 请求头，请先调用 initialize"),
            None,
            DEFAULT_PROTOCOL_VERSION,
        );
    };
    let Some(sess) = s.mcp_server.get_and_touch(&cfg.tenant_id, sid).await else {
        return json_resp(
            StatusCode::NOT_FOUND,
            jsonrpc_err(id_val.unwrap_or(Value::Null), -32001, "MCP 会话不存在或已过期，请重新 initialize"),
            None,
            DEFAULT_PROTOCOL_VERSION,
        );
    };
    let proto = sess.protocol_version.clone();
    let rpc_id = id_val.unwrap_or(Value::Null);

    match method.as_str() {
        "tools/list" => {
            let tools = build_tool_catalog(&cfg.policy);
            let cnt = tools.len();
            record_call(&s, RecordCallInput {
                tenant_id: cfg.tenant_id.clone(),
                kind: "mcp",
                trace_id: sess.trace_id.clone(),
                seq: sess.next_seq(),
                direction: "inbound",
                client: sess.client_name.clone(),
                actor: format!("policy:{}", cfg.policy),
                target: "kunaiflow-mcp".into(),
                action: "tools/list".into(),
                transport: "streamable-http".into(),
                status: "success",
                summary: format!("返回 {cnt} 个安全工具（policy={}）", cfg.policy),
                ..Default::default()
            }).await;
            json_resp(StatusCode::OK, jsonrpc_ok(rpc_id, json!({ "tools": tools })), Some(&sess.id), &proto)
        }
        "tools/call" => {
            let started = Instant::now();
            let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let progress_token = params
                .get("_meta")
                .and_then(|m| m.get("progressToken"))
                .cloned()
                .filter(|v| !v.is_null());
            let wants_sse = headers
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .map(|a| a.contains("text/event-stream"))
                .unwrap_or(false);

            let (result_payload, call_status, summary, ref_run_id) =
                execute_tool(&s, &cfg, &sess.client_name, &tool_name, &args).await;
            let dur_ms = started.elapsed().as_millis() as i64;
            record_call(&s, RecordCallInput {
                tenant_id: cfg.tenant_id.clone(),
                kind: "mcp",
                trace_id: sess.trace_id.clone(),
                seq: sess.next_seq(),
                direction: "inbound",
                client: sess.client_name.clone(),
                actor: format!("policy:{}", cfg.policy),
                target: "kunaiflow-mcp".into(),
                action: format!("tools/call:{tool_name}"),
                transport: "streamable-http".into(),
                status: call_status,
                duration_ms: dur_ms,
                summary,
                request_detail: serde_json::to_string_pretty(&args).unwrap_or_else(|_| args.to_string()),
                response_detail: serde_json::to_string_pretty(&result_payload).unwrap_or_else(|_| result_payload.to_string()),
                ref_run_id,
                ..Default::default()
            }).await;

            let rpc_resp = jsonrpc_ok(rpc_id, result_payload);
            if wants_sse && progress_token.is_some() {
                let pt = progress_token.unwrap();
                let stream = async_stream::stream! {
                    let start_note = json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": { "progressToken": pt, "progress": 1, "total": 2, "message": format!("执行 {tool_name}") }
                    });
                    yield Ok::<Event, std::convert::Infallible>(Event::default().event("message").data(start_note.to_string()));
                    let end_note = json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": { "progressToken": pt, "progress": 2, "total": 2, "message": "完成" }
                    });
                    yield Ok(Event::default().event("message").data(end_note.to_string()));
                    yield Ok(Event::default().event("message").data(rpc_resp.to_string()));
                };
                let mut resp = Sse::new(stream).into_response();
                attach_mcp_headers(&mut resp, Some(&sess.id), &proto);
                resp
            } else {
                json_resp(StatusCode::OK, rpc_resp, Some(&sess.id), &proto)
            }
        }
        "resources/list" => {
            let resources = vec![
                json!({
                    "uri": "kunaiflow://projects",
                    "name": "授权项目列表",
                    "description": "当前 MCP 授权范围内的项目快照（已脱敏）",
                    "mimeType": "application/json"
                }),
                json!({
                    "uri": "kunaiflow://pipelines",
                    "name": "授权流水线列表",
                    "description": "当前 MCP 授权范围内的流水线快照",
                    "mimeType": "application/json"
                }),
                json!({
                    "uri": "kunaiflow://agents",
                    "name": "跨平台探针快照",
                    "description": "探针在线状态、标签与预授权动作列表",
                    "mimeType": "application/json"
                }),
            ];
            json_resp(StatusCode::OK, jsonrpc_ok(rpc_id, json!({ "resources": resources })), Some(&sess.id), &proto)
        }
        "resources/read" => {
            let started = Instant::now();
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("").trim().to_string();
            match read_resource(&s, &cfg, &uri).await {
                Ok(val) => {
                    record_call(&s, RecordCallInput {
                        tenant_id: cfg.tenant_id.clone(),
                        kind: "mcp",
                        trace_id: sess.trace_id.clone(),
                        seq: sess.next_seq(),
                        direction: "inbound",
                        client: sess.client_name.clone(),
                        actor: format!("policy:{}", cfg.policy),
                        target: "kunaiflow-mcp".into(),
                        action: format!("resources/read:{uri}"),
                        transport: "streamable-http".into(),
                        status: "success",
                        duration_ms: started.elapsed().as_millis() as i64,
                        summary: format!("读取资源 {uri}"),
                        response_detail: val.to_string(),
                        ..Default::default()
                    }).await;
                    json_resp(StatusCode::OK, jsonrpc_ok(rpc_id, val), Some(&sess.id), &proto)
                }
                Err(err) => {
                    record_call(&s, RecordCallInput {
                        tenant_id: cfg.tenant_id.clone(),
                        kind: "mcp",
                        trace_id: sess.trace_id.clone(),
                        seq: sess.next_seq(),
                        direction: "inbound",
                        client: sess.client_name.clone(),
                        actor: format!("policy:{}", cfg.policy),
                        target: "kunaiflow-mcp".into(),
                        action: format!("resources/read:{uri}"),
                        transport: "streamable-http".into(),
                        status: "failure",
                        duration_ms: started.elapsed().as_millis() as i64,
                        summary: err.clone(),
                        ..Default::default()
                    }).await;
                    json_resp(StatusCode::OK, jsonrpc_err(rpc_id, -32002, err), Some(&sess.id), &proto)
                }
            }
        }
        other => json_resp(
            StatusCode::OK,
            jsonrpc_err(rpc_id, -32601, format!("Method not found: {other}")),
            Some(&sess.id),
            &proto,
        ),
    }
}

pub async fn handle_mcp_get(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let (cfg, _) = match guard_mcp_request(&s, &headers, &query, "GET /mcp").await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    let Some(sid) = headers
        .get(&HEADER_SESSION_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return json_resp(
            StatusCode::BAD_REQUEST,
            json!({ "error": "缺少 Mcp-Session-Id 请求头" }),
            None,
            DEFAULT_PROTOCOL_VERSION,
        );
    };
    let Some(sess) = s.mcp_server.get_and_touch(&cfg.tenant_id, sid).await else {
        return json_resp(
            StatusCode::NOT_FOUND,
            json!({ "error": "MCP 会话不存在或已过期" }),
            None,
            DEFAULT_PROTOCOL_VERSION,
        );
    };
    let mut rx = sess.disconnect_tx.subscribe();
    let proto = sess.protocol_version.clone();
    let sid_owned = sess.id.clone();
    let stream = async_stream::stream! {
        let mut tick = tokio::time::interval(Duration::from_secs(20));
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    yield Ok::<Event, std::convert::Infallible>(Event::default().comment("keepalive"));
                }
                res = rx.changed() => {
                    if res.is_err() || *rx.borrow() {
                        break;
                    }
                }
            }
        }
    };
    let mut resp = Sse::new(stream).keep_alive(KeepAlive::default()).into_response();
    attach_mcp_headers(&mut resp, Some(&sid_owned), &proto);
    resp
}

pub async fn handle_mcp_delete(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let (cfg, _) = match guard_mcp_request(&s, &headers, &query, "DELETE /mcp").await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    let Some(sid) = headers
        .get(&HEADER_SESSION_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return json_resp(
            StatusCode::BAD_REQUEST,
            json!({ "error": "缺少 Mcp-Session-Id 请求头" }),
            None,
            DEFAULT_PROTOCOL_VERSION,
        );
    };
    if let Some(sess) = s.mcp_server.remove_session(&cfg.tenant_id, sid).await {
        record_call(&s, RecordCallInput {
            tenant_id: cfg.tenant_id.clone(),
            kind: "mcp",
            trace_id: sess.trace_id.clone(),
            seq: sess.next_seq(),
            direction: "inbound",
            client: sess.client_name.clone(),
            actor: format!("policy:{}", cfg.policy),
            target: "kunaiflow-mcp".into(),
            action: "session.close".into(),
            transport: "streamable-http".into(),
            status: "success",
            summary: "客户端主动结束 MCP 会话".into(),
            ..Default::default()
        }).await;
    }
    let mut resp = (StatusCode::NO_CONTENT, Body::empty()).into_response();
    attach_mcp_headers(&mut resp, None, DEFAULT_PROTOCOL_VERSION);
    resp
}

// ─────────────── Management REST APIs ───────────────

pub async fn get_config(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let cfg = ensure_config_row(&s, &auth.tenant_id).await?;
    let is_admin = auth.role == "admin";
    let token_plain = if is_admin {
        crypto::open(&s.key, &cfg.token_ciphertext).unwrap_or_default()
    } else {
        String::new()
    };
    let active_sessions_count = s.mcp_server.active_count(&auth.tenant_id).await;
    let tools: Vec<String> = build_tool_catalog(&cfg.policy)
        .into_iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(String::from))
        .collect();
    Ok(Json(json!({
        "enabled": cfg.enabled,
        "policy": cfg.policy,
        "token_hint": cfg.token_hint,
        "token": token_plain,
        "project_scope": cfg.project_scope,
        "allowed_project_ids": cfg.allowed_project_ids,
        "origin_strict": cfg.origin_strict,
        "allowed_origins": cfg.allowed_origins,
        "active_sessions_count": active_sessions_count,
        "updated_at": cfg.updated_at,
        "is_admin": is_admin,
        "tools": tools,
    })))
}

#[derive(Deserialize)]
pub struct UpdateMcpConfigReq {
    pub enabled: Option<bool>,
    pub policy: Option<String>,
    pub project_scope: Option<String>,
    pub allowed_project_ids: Option<Vec<String>>,
    pub origin_strict: Option<bool>,
    pub allowed_origins: Option<Vec<String>>,
}

pub async fn update_config(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<UpdateMcpConfigReq>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let cur = ensure_config_row(&s, &auth.tenant_id).await?;
    let enabled = req.enabled.unwrap_or(cur.enabled);
    let policy = match req.policy.as_deref().map(str::trim) {
        Some("standard") => "standard".to_string(),
        Some("readonly") => "readonly".to_string(),
        Some(other) if !other.is_empty() => return Err(AppError::bad(format!("无效策略: {other}，仅支持 readonly / standard"))),
        _ => cur.policy.clone(),
    };
    let project_scope = match req.project_scope.as_deref().map(str::trim) {
        Some("selected") => "selected".to_string(),
        Some("all") => "all".to_string(),
        Some(other) if !other.is_empty() => return Err(AppError::bad(format!("无效项目范围: {other}"))),
        _ => cur.project_scope.clone(),
    };
    let allowed_project_ids: Vec<String> = req
        .allowed_project_ids
        .unwrap_or(cur.allowed_project_ids)
        .into_iter()
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect();
    let origin_strict = req.origin_strict.unwrap_or(cur.origin_strict);
    let allowed_origins: Vec<String> = req
        .allowed_origins
        .unwrap_or(cur.allowed_origins)
        .into_iter()
        .map(|x| x.trim().trim_end_matches('/').to_string())
        .filter(|x| !x.is_empty())
        .collect();
    let now = db::now_ts();
    sqlx::query(
        "UPDATE mcp_server_config
         SET enabled = $1, policy = $2, project_scope = $3, allowed_project_ids_json = $4,
             origin_strict = $5, allowed_origins_json = $6, updated_at = $7
         WHERE tenant_id = $8",
    )
    .bind(if enabled { 1i64 } else { 0i64 })
    .bind(&policy)
    .bind(&project_scope)
    .bind(serde_json::to_string(&allowed_project_ids).unwrap_or_else(|_| "[]".into()))
    .bind(if origin_strict { 1i64 } else { 0i64 })
    .bind(serde_json::to_string(&allowed_origins).unwrap_or_else(|_| "[]".into()))
    .bind(&now)
    .bind(&auth.tenant_id)
    .execute(&s.db)
    .await?;

    if !enabled {
        s.mcp_server.disconnect_tenant(&auth.tenant_id).await;
    }
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "mcp_server.config",
        "mcp_server_config",
        &auth.tenant_id,
        "ok",
        &format!("enabled={enabled}, policy={policy}, scope={project_scope}"),
    )
    .await;
    get_config(State(s), auth).await
}

pub async fn rotate_token(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    ensure_config_row(&s, &auth.tenant_id).await?;
    let token = generate_mcp_token();
    let hash = crypto::sha256_hex(token.as_bytes());
    let ct = crypto::seal(&s.key, &token).map_err(AppError::internal)?;
    let hint = token_hint_of(&token);
    let now = db::now_ts();
    sqlx::query(
        "UPDATE mcp_server_config SET token_hash = $1, token_ciphertext = $2, token_hint = $3, updated_at = $4 WHERE tenant_id = $5",
    )
    .bind(&hash)
    .bind(&ct)
    .bind(&hint)
    .bind(&now)
    .bind(&auth.tenant_id)
    .execute(&s.db)
    .await?;
    let disconnected = s.mcp_server.disconnect_tenant(&auth.tenant_id).await;
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "mcp_server.rotate_token",
        "mcp_server_config",
        &auth.tenant_id,
        "ok",
        &format!("disconnected={disconnected}"),
    )
    .await;
    Ok(Json(json!({ "token": token, "token_hint": hint, "disconnected": disconnected })))
}

pub async fn list_sessions(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let sessions = s.mcp_server.list_sessions(&auth.tenant_id).await;
    Ok(Json(json!({ "items": sessions })))
}

pub async fn kick_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Path(sid): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let removed = s.mcp_server.remove_session(&auth.tenant_id, &sid).await;
    if removed.is_none() {
        return Err(AppError::not_found("会话不存在或已断开"));
    }
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "mcp_server.kick_session",
        "mcp_session",
        &sid,
        "ok",
        "",
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_guard_checks() {
        assert!(is_origin_allowed(None, true, &[], Some("example.com")));
        assert!(is_origin_allowed(Some("https://evil.example.com"), false, &[], Some("example.com")));
        assert!(!is_origin_allowed(Some("https://evil.example.com"), true, &[], Some("example.com")));
        assert!(is_origin_allowed(Some("https://example.com"), true, &[], Some("example.com")));
        assert!(is_origin_allowed(Some("http://127.0.0.1:8090"), true, &[], Some("example.com")));
        assert!(is_origin_allowed(Some("http://localhost:5173"), true, &[], Some("example.com")));
        assert!(!is_origin_allowed(Some("http://localhost.evil.com"), true, &[], Some("example.com")));
        assert!(is_origin_allowed(
            Some("https://cursor.local"),
            true,
            &["https://cursor.local/".to_string()],
            Some("example.com")
        ));
    }

    #[test]
    fn tool_catalog_enforces_lean_safe_scope() {
        let ro = build_tool_catalog("readonly");
        let ro_names: Vec<&str> = ro.iter().filter_map(|t| t.get("name").and_then(Value::as_str)).collect();
        assert_eq!(ro_names.len(), 11);
        assert!(!ro_names.contains(&"trigger_pipeline"));
        assert!(!ro_names.contains(&"check_monitor"));
        assert!(ro_names.contains(&"list_monitors"));
        assert!(ro_names.contains(&"diagnose_build"));

        let std = build_tool_catalog("standard");
        let std_names: Vec<&str> = std.iter().filter_map(|t| t.get("name").and_then(Value::as_str)).collect();
        assert_eq!(std_names.len(), 13);
        assert!(std_names.contains(&"trigger_pipeline"));
        assert!(std_names.contains(&"check_monitor"));

        for name in std_names {
            assert!(!name.contains("upsert"), "unexpected mutation tool: {name}");
            assert!(!name.contains("update"), "unexpected mutation tool: {name}");
            assert!(!name.contains("delete"), "unexpected mutation tool: {name}");
            assert!(!name.contains("approval"), "unexpected approval tool: {name}");
        }
    }

    #[test]
    fn project_scope_filtering() {
        assert!(check_project_allowed("all", &[], "p1"));
        assert!(!check_project_allowed("selected", &["p1".into()], "p2"));
        assert!(check_project_allowed("selected", &["p1".into(), "p2".into()], "p2"));
    }
}
