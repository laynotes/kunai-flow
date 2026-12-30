use std::{
    collections::{BTreeMap, HashSet},
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{LazyLock, Mutex as StdMutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{Path as AxumPath, Query, State},
    http::{
        header::{self, HeaderMap, HeaderName, HeaderValue},
        Uri,
    },
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::Row;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStderr, Command};
use tokio::sync::mpsc;

use crate::{
    auth::Auth,
    crypto, db,
    error::{ApiResult, AppError},
    routes::{evaluate_dry_run, DryRunReq},
    state::AppState,
};

const DEFAULT_TIMEOUT_SECS: u64 = 90;
const FETCH_MODELS_TIMEOUT: Duration = Duration::from_secs(20);
const CLI_TIMEOUT: Duration = Duration::from_secs(180);
const RESPONSE_LIMIT: usize = 1024 * 1024;
const STDERR_LIMIT: usize = 16 * 1024;
const EFFORT_ORDER: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const ALLOWED_LOCAL_CLIS: &[(&str, &str)] = &[
    ("Codex", "codex"),
    ("Claude", "claude"),
    ("Antigravity", "agy"),
    ("Gemini", "gemini"),
    ("Ollama", "ollama"),
];
const FORBIDDEN_HEADERS: &[&str] = &[
    "authorization",
    "host",
    "accept",
    "accept-encoding",
    "content-type",
    "content-length",
    "content-encoding",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
    "expect",
];

static AGY_MODEL_EFFORTS: LazyLock<StdMutex<BTreeMap<String, Vec<String>>>> =
    LazyLock::new(|| StdMutex::new(BTreeMap::new()));

static STREAM_HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});


pub mod call_logs;
pub mod mcp_server;
mod assistant;
mod diagnosis;
mod local_cli;

pub use assistant::*;
pub use diagnosis::*;
#[cfg(test)]
pub use local_cli::*;
use local_cli::{canonical_local_cli, discover_local_clis, run_local_cli};

// ─────────────── URL / Header / Secret Helpers ───────────────

pub fn normalized_base_url(base_url: &str) -> &str {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        "https://api.openai.com"
    } else {
        trimmed.trim_end_matches('/')
    }
}

pub fn models_endpoint_url(base_url: &str) -> String {
    let base = normalized_base_url(base_url);
    let base = base
        .strip_suffix("/chat/completions")
        .unwrap_or(base)
        .trim_end_matches('/');
    if base.ends_with("/models") {
        base.to_owned()
    } else if base.ends_with("/v1") || base.ends_with("/v1beta/openai") {
        format!("{base}/models")
    } else {
        format!("{base}/v1/models")
    }
}

pub fn chat_completions_url(base_url: &str) -> String {
    let base = normalized_base_url(base_url);
    let base = base
        .strip_suffix("/models")
        .unwrap_or(base)
        .trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_owned()
    } else if base.ends_with("/v1") || base.ends_with("/v1beta/openai") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

pub fn validate_base_url(url: &str) -> Result<Uri, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("请填写服务地址".into());
    }
    let uri: Uri = trimmed.parse().map_err(|_| "服务地址格式无效".to_string())?;
    let scheme = uri.scheme_str().unwrap_or("");
    if !matches!(scheme, "http" | "https") || uri.host().is_none() {
        return Err("请使用 HTTP 或 HTTPS 的服务地址".into());
    }
    if trimmed.contains(['?', '#'])
        || uri.authority().is_none_or(|authority| {
            authority.as_str().contains('@')
                || authority.host().is_empty()
                || (authority.as_str() != authority.host()
                    && authority.port_u16().unwrap_or(0) == 0)
        })
    {
        return Err("服务地址不能包含查询参数、片段或凭据信息".into());
    }
    Ok(uri)
}

pub fn is_local_host(uri: &Uri) -> bool {
    uri.host().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost") || matches!(host, "127.0.0.1" | "[::1]" | "::1")
    })
}

pub fn same_api_endpoint(a: &str, b: &str) -> bool {
    let norm = |raw: &str| -> Option<(String, String, u16, String)> {
        let uri: Uri = raw.trim().parse().ok()?;
        let scheme = uri.scheme_str()?.to_ascii_lowercase();
        let host = uri.host()?.to_ascii_lowercase();
        let default_port = if scheme == "https" { 443 } else { 80 };
        let port = uri.port_u16().unwrap_or(default_port);
        let path = uri.path().trim_end_matches('/').to_string();
        Some((scheme, host, port, path))
    };
    matches!((norm(a), norm(b)), (Some(x), Some(y)) if x == y)
}

fn validate_custom_headers(headers: &BTreeMap<String, String>, allow_empty: bool) -> Result<HeaderMap, String> {
    if headers.len() > 16 {
        return Err("自定义请求头不能超过 16 个".into());
    }
    let mut map = HeaderMap::new();
    for (raw_name, raw_val) in headers {
        let name = raw_name.trim();
        let parsed_name = HeaderName::from_bytes(name.as_bytes())
            .ok()
            .filter(|k| k.as_str().len() <= 128 && !map.contains_key(k))
            .ok_or_else(|| format!("自定义请求头名称无效或重复: {name}"))?;
        if FORBIDDEN_HEADERS.contains(&parsed_name.as_str()) {
            return Err(format!("不能覆盖系统请求头: {}", parsed_name.as_str()));
        }
        if raw_val.len() > 4096 || raw_val.chars().any(char::is_control) {
            return Err(format!("自定义请求头「{name}」的值无效"));
        }
        if raw_val.trim().is_empty() {
            if allow_empty {
                continue;
            }
            return Err(format!("请填写自定义请求头「{name}」的值"));
        }
        let mut hv = HeaderValue::from_str(raw_val)
            .map_err(|_| format!("自定义请求头「{name}」的值无效"))?;
        hv.set_sensitive(true);
        map.insert(parsed_name, hv);
    }
    Ok(map)
}

fn redact_secrets(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for s in secrets {
        let t = s.trim();
        if t.len() >= 4 {
            out = out.replace(t, "***");
        }
    }
    out
}

fn normalize_reasoning_effort(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}

fn dedup_models(models: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for m in models {
        for part in m.split([',', '\n']).map(str::trim) {
            if !part.is_empty() && seen.insert(part.to_string()) {
                out.push(part.to_string());
            }
        }
    }
    out
}

// ─────────────── DB Provider Representation ───────────────

#[derive(Clone)]
struct ResolvedApiProvider {
    id: String,
    name: String,
    base_url: String,
    api_key: String,
    default_model: String,
    models: Vec<String>,
    timeout_secs: u64,
    custom_headers: BTreeMap<String, String>,
}

fn open_custom_headers(key: &[u8; 32], json_str: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(json_str) else {
        return out;
    };
    for (k, v) in obj {
        if let Some(ct) = v.as_str() {
            if let Ok(plain) = crypto::open(key, ct) {
                out.insert(k, plain);
            }
        }
    }
    out
}

fn header_names_from_json(json_str: &str) -> Vec<String> {
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(json_str) else {
        return Vec::new();
    };
    obj.keys().cloned().collect()
}

fn seal_custom_headers(
    key: &[u8; 32],
    incoming: &BTreeMap<String, String>,
    existing_json: Option<&str>,
) -> Result<String, String> {
    if incoming.len() > 16 {
        return Err("自定义请求头不能超过 16 个".into());
    }
    let existing_map: Map<String, Value> = existing_json
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut sealed = Map::new();
    for (raw_name, raw_val) in incoming {
        let name = raw_name.trim();
        if name.is_empty() {
            continue;
        }
        let parsed_name = HeaderName::from_bytes(name.as_bytes())
            .ok()
            .filter(|k| k.as_str().len() <= 128)
            .ok_or_else(|| format!("自定义请求头名称无效: {name}"))?;
        if FORBIDDEN_HEADERS.contains(&parsed_name.as_str()) {
            return Err(format!("不能覆盖系统请求头: {}", parsed_name.as_str()));
        }
        if sealed.keys().any(|k| k.eq_ignore_ascii_case(name)) {
            return Err(format!("自定义请求头重复: {name}"));
        }
        if raw_val.trim().is_empty() {
            let old_ct = existing_map
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .and_then(|(_, v)| v.as_str());
            if let Some(ct) = old_ct {
                sealed.insert(name.to_string(), Value::String(ct.to_string()));
            } else {
                return Err(format!("请填写自定义请求头「{name}」的值"));
            }
        } else {
            if raw_val.len() > 4096 || raw_val.chars().any(char::is_control) {
                return Err(format!("自定义请求头「{name}」的值无效"));
            }
            HeaderValue::from_str(raw_val)
                .map_err(|_| format!("自定义请求头「{name}」的值无效"))?;
            let ct = crypto::seal(key, raw_val)?;
            sealed.insert(name.to_string(), Value::String(ct));
        }
    }
    Ok(Value::Object(sealed).to_string())
}

fn provider_row_public(r: &sqlx::postgres::PgRow) -> Value {
    let models: Vec<String> = serde_json::from_str(&db::col_str(r, "models_json")).unwrap_or_default();
    let header_names = header_names_from_json(&db::col_str(r, "custom_headers_json"));
    let api_key_ct = db::col_str(r, "api_key_ciphertext");
    json!({
        "id": db::col_str(r, "id"),
        "name": db::col_str(r, "name"),
        "kind": db::col_str(r, "kind"),
        "base_url": db::col_str(r, "base_url"),
        "has_api_key": !api_key_ct.trim().is_empty(),
        "default_model": db::col_str(r, "default_model"),
        "models": models,
        "context_window": db::col_i64(r, "context_window").max(4096),
        "timeout_secs": db::col_i64(r, "timeout_secs").max(0),
        "multi_modal": db::col_i64(r, "multi_modal") != 0,
        "custom_header_names": header_names,
        "custom_headers": header_names_from_json(&db::col_str(r, "custom_headers_json"))
            .into_iter()
            .map(|name| json!({ "name": name, "has_value": true }))
            .collect::<Vec<_>>(),
        "created_at": db::col_str(r, "created_at"),
        "updated_at": db::col_str(r, "updated_at"),
    })
}

async fn load_provider_resolved(
    s: &Arc<AppState>,
    tenant_id: &str,
    provider_id: &str,
) -> Result<Option<ResolvedApiProvider>, String> {
    let row = sqlx::query("SELECT * FROM ai_provider WHERE id = $1 AND tenant_id = $2")
        .bind(provider_id)
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await
        .map_err(|e| format!("查询模型提供商失败: {e}"))?;
    let Some(r) = row else { return Ok(None) };
    let ct = db::col_str(&r, "api_key_ciphertext");
    let api_key = if ct.trim().is_empty() {
        String::new()
    } else {
        crypto::open(&s.key, &ct).map_err(|_| "解密 API Key 失败，请重新填写保存".to_string())?
    };
    let models: Vec<String> = serde_json::from_str(&db::col_str(&r, "models_json")).unwrap_or_default();
    let custom_headers = open_custom_headers(&s.key, &db::col_str(&r, "custom_headers_json"));
    let t = db::col_i64(&r, "timeout_secs");
    let timeout_secs = if t <= 0 { DEFAULT_TIMEOUT_SECS } else { (t as u64).clamp(1, 600) };
    Ok(Some(ResolvedApiProvider {
        id: db::col_str(&r, "id"),
        name: db::col_str(&r, "name"),
        base_url: db::col_str(&r, "base_url"),
        api_key,
        default_model: db::col_str(&r, "default_model"),
        models,
        timeout_secs,
        custom_headers,
    }))
}

async fn load_tenant_ai_settings_row(
    s: &Arc<AppState>,
    tenant_id: &str,
) -> Result<(String, String, String, String, String, String), sqlx::Error> {
    let row = sqlx::query("SELECT mode, active_provider_id, active_model, local_command, local_model, reasoning_effort FROM ai_settings WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await?;
    Ok(match row {
        Some(r) => (
            db::col_str(&r, "mode"),
            db::col_str(&r, "active_provider_id"),
            db::col_str(&r, "active_model"),
            db::col_str(&r, "local_command"),
            db::col_str(&r, "local_model"),
            db::col_str(&r, "reasoning_effort"),
        ),
        None => ("api".into(), String::new(), String::new(), String::new(), String::new(), String::new()),
    })
}

async fn upsert_tenant_ai_settings(
    s: &Arc<AppState>,
    tenant_id: &str,
    mode: &str,
    active_provider_id: &str,
    active_model: &str,
    local_command: &str,
    local_model: &str,
    reasoning_effort: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO ai_settings (tenant_id, mode, active_provider_id, active_model, local_command, local_model, reasoning_effort, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (tenant_id) DO UPDATE SET
           mode = EXCLUDED.mode,
           active_provider_id = EXCLUDED.active_provider_id,
           active_model = EXCLUDED.active_model,
           local_command = EXCLUDED.local_command,
           local_model = EXCLUDED.local_model,
           reasoning_effort = EXCLUDED.reasoning_effort,
           updated_at = EXCLUDED.updated_at",
    )
    .bind(tenant_id)
    .bind(mode)
    .bind(active_provider_id)
    .bind(active_model)
    .bind(local_command)
    .bind(local_model)
    .bind(reasoning_effort)
    .bind(db::now_ts())
    .execute(&s.db)
    .await?;
    Ok(())
}

// ─────────────── OpenAI-Compatible HTTP Client ───────────────

fn build_request_headers(
    uri: &Uri,
    api_key: &str,
    custom_headers: &BTreeMap<String, String>,
) -> Result<HeaderMap, String> {
    let mut headers = validate_custom_headers(custom_headers, false)?;
    let key = api_key.trim();
    if !key.is_empty() {
        let mut hv = HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| "API Key 格式无效".to_string())?;
        hv.set_sensitive(true);
        headers.insert(header::AUTHORIZATION, hv);
    } else if !is_local_host(uri) {
        return Err("请填写 API 密钥（本地 localhost / 127.0.0.1 服务可留空）".into());
    }
    Ok(headers)
}

fn secret_list(api_key: &str, custom_headers: &BTreeMap<String, String>) -> Vec<String> {
    let mut secrets = Vec::new();
    if !api_key.trim().is_empty() {
        secrets.push(api_key.trim().to_string());
    }
    for v in custom_headers.values() {
        if !v.trim().is_empty() {
            secrets.push(v.trim().to_string());
        }
    }
    secrets
}

fn parse_models_response(body: &Value) -> Vec<String> {
    let mut models = Vec::new();
    let push_id = |out: &mut Vec<String>, item: &Value| {
        if let Some(s) = item.as_str() {
            out.push(s.to_string());
        } else if let Some(s) = item
            .get("id")
            .or_else(|| item.get("name"))
            .or_else(|| item.get("model"))
            .and_then(Value::as_str)
        {
            out.push(s.to_string());
        }
    };
    if let Some(arr) = body.get("data").and_then(Value::as_array) {
        for item in arr {
            push_id(&mut models, item);
        }
    } else if let Some(arr) = body.get("models").and_then(Value::as_array) {
        for item in arr {
            push_id(&mut models, item);
        }
    } else if let Some(arr) = body.as_array() {
        for item in arr {
            push_id(&mut models, item);
        }
    }
    dedup_models(models)
}

async fn fetch_models_from_provider(
    base_url: &str,
    api_key: &str,
    custom_headers: &BTreeMap<String, String>,
    timeout_secs: u64,
) -> Result<(Vec<String>, u128), String> {
    let _ = validate_base_url(base_url)?;
    let url = models_endpoint_url(base_url);
    let uri = validate_base_url(&url)?;
    let mut headers = build_request_headers(&uri, api_key, custom_headers)?;
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    let secrets = secret_list(api_key, custom_headers);
    let timeout = if timeout_secs == 0 {
        FETCH_MODELS_TIMEOUT
    } else {
        Duration::from_secs(timeout_secs.clamp(5, 60))
    };
    let start = Instant::now();
    let resp = STREAM_HTTP
        .get(&url)
        .headers(headers)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| format!("连接模型服务失败: {}", redact_secrets(&e.to_string(), &secrets)))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取模型响应失败: {}", redact_secrets(&e.to_string(), &secrets)))?;
    let elapsed_ms = start.elapsed().as_millis();
    if !status.is_success() {
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| text.chars().take(240).collect());
        return Err(format!("模型接口返回 HTTP {status}: {}", redact_secrets(&detail, &secrets)));
    }
    let val: Value = serde_json::from_str(&text).map_err(|_| "模型列表响应不是合法 JSON".to_string())?;
    let models = parse_models_response(&val);
    Ok((models, elapsed_ms))
}

#[derive(Debug)]
enum StreamEvt {
    Reasoning(String),
    Delta(String),
    Done,
    Error(String),
}

async fn call_openai_chat(
    provider: &ResolvedApiProvider,
    model: &str,
    messages: Vec<Value>,
    stream: bool,
    reasoning_effort: Option<&str>,
    tx: Option<&mpsc::Sender<StreamEvt>>,
) -> Result<(String, String), String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("未指定模型名称，请先在「AI 模型配置」中选择默认模型".into());
    }
    let _ = validate_base_url(&provider.base_url)?;
    let url = chat_completions_url(&provider.base_url);
    let uri = validate_base_url(&url)?;
    let mut headers = build_request_headers(&uri, &provider.api_key, &provider.custom_headers)?;
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if stream {
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/event-stream, application/json"),
        );
    }
    let secrets = secret_list(&provider.api_key, &provider.custom_headers);
    let timeout = Duration::from_secs(provider.timeout_secs.clamp(15, 600));
    let mut payload = Map::new();
    payload.insert("model".into(), json!(model));
    payload.insert("messages".into(), json!(messages));
    payload.insert("stream".into(), json!(stream));
    let api_effort = reasoning_effort
        .and_then(normalize_reasoning_effort)
        .map(|eff| match eff {
            "xhigh" | "max" => "high",
            other => other,
        });
    if let Some(eff) = api_effort {
        payload.insert("reasoning_effort".into(), json!(eff));
    }
    let mut resp = STREAM_HTTP
        .post(&url)
        .headers(headers.clone())
        .json(&Value::Object(payload.clone()))
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| format!("请求 AI 服务失败: {}", redact_secrets(&e.to_string(), &secrets)))?;
    let mut status = resp.status();
    if status == reqwest::StatusCode::BAD_REQUEST && api_effort.is_some() {
        let err_text = resp.text().await.unwrap_or_default();
        payload.remove("reasoning_effort");
        let retry_res = STREAM_HTTP
            .post(&url)
            .headers(headers)
            .json(&Value::Object(payload))
            .timeout(timeout)
            .send()
            .await;
        if let Ok(r2) = retry_res {
            resp = r2;
            status = resp.status();
        } else {
            let detail = serde_json::from_str::<Value>(&err_text)
                .ok()
                .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| err_text.chars().take(300).collect());
            return Err(format!("AI 服务返回 HTTP 400: {}", redact_secrets(&detail, &secrets)));
        }
    }
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| text.chars().take(300).collect());
        return Err(format!("AI 服务返回 HTTP {status}: {}", redact_secrets(&detail, &secrets)));
    }

    if !stream || !content_type.contains("text/event-stream") {
        let text = resp.text().await.map_err(|e| format!("读取 AI 响应失败: {e}"))?;
        let body: Value = serde_json::from_str(&text)
            .map_err(|_| format!("AI 响应解析失败: {}", redact_secrets(&text.chars().take(240).collect::<String>(), &secrets)))?;
        let content = body
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let reasoning = body
            .pointer("/choices/0/message/reasoning_content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if content.trim().is_empty() && reasoning.trim().is_empty() {
            return Err("AI 服务未返回有效内容".into());
        }
        if let Some(tx) = tx {
            if !reasoning.is_empty() {
                let _ = tx.send(StreamEvt::Reasoning(reasoning.clone())).await;
            }
            if !content.is_empty() {
                let _ = tx.send(StreamEvt::Delta(content.clone())).await;
            }
        }
        return Ok((content, reasoning));
    }

    let mut byte_stream = resp.bytes_stream();
    let mut raw_buf: Vec<u8> = Vec::new();
    let mut full_content = String::new();
    let mut full_reasoning = String::new();

    while let Some(chunk_res) = byte_stream.next().await {
        let chunk = chunk_res.map_err(|e| format!("AI 流式传输中断: {}", redact_secrets(&e.to_string(), &secrets)))?;
        raw_buf.extend_from_slice(&chunk);
        if raw_buf.len() > RESPONSE_LIMIT * 2 {
            return Err("AI 流式响应超出大小限制".into());
        }
        while let Some(nl_pos) = raw_buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = raw_buf.drain(..=nl_pos).collect();
            let line = String::from_utf8_lossy(&line_bytes);
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(':') {
                continue;
            }
            let Some(data) = trimmed.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if let Some(err_msg) = v.pointer("/error/message").and_then(Value::as_str) {
                return Err(format!("AI 服务错误: {}", redact_secrets(err_msg, &secrets)));
            }
            if let Some(r) = v
                .pointer("/choices/0/delta/reasoning_content")
                .and_then(Value::as_str)
            {
                if !r.is_empty() {
                    full_reasoning.push_str(r);
                    if let Some(tx) = tx {
                        let _ = tx.send(StreamEvt::Reasoning(r.to_string())).await;
                    }
                }
            }
            if let Some(c) = v
                .pointer("/choices/0/delta/content")
                .and_then(Value::as_str)
            {
                if !c.is_empty() {
                    full_content.push_str(c);
                    if let Some(tx) = tx {
                        let _ = tx.send(StreamEvt::Delta(c.to_string())).await;
                    }
                }
            }
        }
    }

    if !raw_buf.is_empty() {
        let tail = String::from_utf8_lossy(&raw_buf);
        let trimmed = tail.trim();
        if let Some(data) = trimmed.strip_prefix("data:").map(str::trim) {
            if data != "[DONE]" {
                if let Ok(v) = serde_json::from_str::<Value>(data) {
                    if let Some(c) = v.pointer("/choices/0/delta/content").and_then(Value::as_str) {
                        if !c.is_empty() {
                            full_content.push_str(c);
                            if let Some(tx) = tx {
                                let _ = tx.send(StreamEvt::Delta(c.to_string())).await;
                            }
                        }
                    }
                }
            }
        }
    }

    if full_content.trim().is_empty() {
        return Err("AI 服务未返回文本内容".into());
    }
    Ok((full_content, full_reasoning))
}


// ─────────────── Unified Completion for Existing Features (ai_api_test) ───────────────

async fn resolve_kunaiproxy_fallback(s: &Arc<AppState>, tenant_id: &str) -> Result<(ResolvedApiProvider, String), String> {
    let base = s.cfg.kunaiproxy_url.trim_end_matches('/').to_string();
    let mut key = s.cfg.kunaiproxy_key.clone();
    if let Some(cid) = key.strip_prefix("cred:") {
        key = crate::engine::decrypt_credential(s, tenant_id, cid).await?;
    }
    let model = if !s.cfg.kunaiproxy_model.is_empty() {
        s.cfg.kunaiproxy_model.clone()
    } else {
        let (models, _) = fetch_models_from_provider(&base, &key, &BTreeMap::new(), 15)
            .await
            .map_err(|e| format!("无法连接 KunAIProxy（也未在「AI 模型配置」中添加提供商）: {e}"))?;
        models.into_iter().next().unwrap_or_default()
    };
    if model.is_empty() {
        return Err("KunAIProxy 无可用模型，请在「AI 模型配置」添加提供商或设置 KUNAIPROXY_MODEL".into());
    }
    Ok((
        ResolvedApiProvider {
            id: "env-kunaiproxy".into(),
            name: "KunAIProxy (环境变量)".into(),
            base_url: base,
            api_key: key,
            default_model: model.clone(),
            models: vec![model.clone()],
            timeout_secs: 180,
            custom_headers: BTreeMap::new(),
        },
        model,
    ))
}

fn estimate_tokens(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    ((text.chars().count() as f64) / 3.0).ceil() as i64
}

pub async fn complete_for_tenant_traced(
    state: &Arc<AppState>,
    tenant_id: &str,
    system_prompt: &str,
    user_prompt: &str,
    client: &str,
    actor: &str,
    action: &str,
    ref_run_id: &str,
) -> Result<(String, String, String), String> {
    complete_for_tenant_traced_with_policy(
        state,
        tenant_id,
        system_prompt,
        user_prompt,
        client,
        actor,
        action,
        ref_run_id,
        true,
    )
    .await
}

pub(crate) async fn complete_for_tenant_traced_with_policy(
    state: &Arc<AppState>,
    tenant_id: &str,
    system_prompt: &str,
    user_prompt: &str,
    client: &str,
    actor: &str,
    action: &str,
    ref_run_id: &str,
    allow_local_cli: bool,
) -> Result<(String, String, String), String> {
    let trace_id = crate::call_logs::new_ai_trace_id();
    let started = std::time::Instant::now();
    let (mode, active_pid, active_model, local_cmd, local_model, effort) =
        load_tenant_ai_settings_row(state, tenant_id)
            .await
            .unwrap_or_else(|_| ("api".into(), String::new(), String::new(), String::new(), String::new(), String::new()));

    let in_tokens = estimate_tokens(system_prompt) + estimate_tokens(user_prompt);
    let req_detail = format!("system:\n{system_prompt}\n\nuser:\n{user_prompt}");

    if allow_local_cli && mode == "local_cli" && !local_cmd.trim().is_empty() {
        let prompt = format!("system:\n{system_prompt}\n\nuser:\n{user_prompt}");
        let model_label = if local_model.trim().is_empty() {
            format!("{local_cmd} (默认)")
        } else {
            local_model.clone()
        };
        let res = run_local_cli(&local_cmd, &local_model, &effort, &prompt, None).await;
        let dur_ms = started.elapsed().as_millis() as i64;
        let (status, out_tok, summary, resp_detail) = match &res {
            Ok(text) => (
                "success",
                estimate_tokens(text),
                format!("本地 CLI 完成（{} 字符）", text.chars().count()),
                text.clone(),
            ),
            Err(err) => (
                if err.contains("超时") || err.to_ascii_lowercase().contains("timeout") { "timeout" } else { "failure" },
                0,
                err.clone(),
                err.clone(),
            ),
        };
        crate::call_logs::record_call(state, crate::call_logs::RecordCallInput {
            tenant_id: tenant_id.to_string(),
            kind: "ai",
            trace_id: trace_id.clone(),
            seq: 1,
            direction: "outbound",
            client: client.to_string(),
            actor: actor.to_string(),
            target: format!("本地 CLI · {local_cmd}"),
            action: action.to_string(),
            model: model_label.clone(),
            transport: "local-cli".into(),
            status,
            duration_ms: dur_ms,
            input_tokens: in_tokens,
            output_tokens: out_tok,
            summary,
            request_detail: req_detail,
            response_detail: resp_detail,
            ref_run_id: ref_run_id.to_string(),
            ..Default::default()
        }).await;
        return res.map(|text| (text, trace_id, model_label));
    }

    let mut chosen: Option<ResolvedApiProvider> = None;
    if !active_pid.trim().is_empty() {
        chosen = load_provider_resolved(state, tenant_id, active_pid.trim()).await?;
    }
    if chosen.is_none() {
        if let Ok(Some(first)) = sqlx::query("SELECT id FROM ai_provider WHERE tenant_id = $1 ORDER BY created_at ASC LIMIT 1")
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await
        {
            chosen = load_provider_resolved(state, tenant_id, &db::col_str(&first, "id")).await?;
        }
    }

    let (provider, model) = if let Some(p) = chosen {
        let m = if !active_model.trim().is_empty() && active_pid == p.id {
            active_model.trim().to_string()
        } else if !p.default_model.trim().is_empty() {
            p.default_model.trim().to_string()
        } else {
            p.models.first().cloned().unwrap_or_default()
        };
        (p, m)
    } else {
        match resolve_kunaiproxy_fallback(state, tenant_id).await {
            Ok(pair) => pair,
            Err(err) => {
                crate::call_logs::record_call(state, crate::call_logs::RecordCallInput {
                    tenant_id: tenant_id.to_string(),
                    kind: "ai",
                    trace_id,
                    seq: 1,
                    direction: "outbound",
                    client: client.to_string(),
                    actor: actor.to_string(),
                    target: "KunAIProxy".into(),
                    action: action.to_string(),
                    transport: "http-api".into(),
                    status: "failure",
                    duration_ms: started.elapsed().as_millis() as i64,
                    input_tokens: in_tokens,
                    summary: err.clone(),
                    request_detail: req_detail,
                    response_detail: err.clone(),
                    ref_run_id: ref_run_id.to_string(),
                    ..Default::default()
                }).await;
                return Err(err);
            }
        }
    };

    let target_name = provider.name.clone();
    let messages = vec![
        json!({ "role": "system", "content": system_prompt }),
        json!({ "role": "user", "content": user_prompt }),
    ];
    let res = call_openai_chat(&provider, &model, messages, false, None, None).await;
    let dur_ms = started.elapsed().as_millis() as i64;
    let (status, out_tok, summary, resp_detail) = match &res {
        Ok((content, _)) => (
            "success",
            estimate_tokens(content),
            format!("完成回复（{} 字符）", content.chars().count()),
            content.clone(),
        ),
        Err(err) => (
            if err.contains("超时") || err.to_ascii_lowercase().contains("timeout") { "timeout" } else { "failure" },
            0,
            err.clone(),
            err.clone(),
        ),
    };
    crate::call_logs::record_call(state, crate::call_logs::RecordCallInput {
        tenant_id: tenant_id.to_string(),
        kind: "ai",
        trace_id: trace_id.clone(),
        seq: 1,
        direction: "outbound",
        client: client.to_string(),
        actor: actor.to_string(),
        target: target_name,
        action: action.to_string(),
        model: model.clone(),
        transport: "http-api".into(),
        status,
        duration_ms: dur_ms,
        input_tokens: in_tokens,
        output_tokens: out_tok,
        summary,
        request_detail: req_detail,
        response_detail: resp_detail,
        ref_run_id: ref_run_id.to_string(),
        ..Default::default()
    }).await;
    res.map(|(content, _)| (content, trace_id, model))
}

pub async fn complete_for_tenant(
    state: &Arc<AppState>,
    tenant_id: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    complete_for_tenant_traced(
        state,
        tenant_id,
        system_prompt,
        user_prompt,
        "Engine / AI API Test",
        "system",
        "ai.complete",
        "",
    )
    .await
    .map(|(content, _, _)| content)
}


// ─────────────── HTTP Handlers ───────────────

pub async fn get_settings(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let (mode, active_pid, active_model, local_cmd, local_model, effort) =
        load_tenant_ai_settings_row(&s, &auth.tenant_id).await?;
    let rows = sqlx::query("SELECT * FROM ai_provider WHERE tenant_id = $1 ORDER BY created_at ASC")
        .bind(&auth.tenant_id)
        .fetch_all(&s.db)
        .await?;
    let providers: Vec<Value> = rows.iter().map(provider_row_public).collect();
    let env_configured = !s.cfg.kunaiproxy_url.trim().is_empty();
    Ok(Json(json!({
        "mode": if mode == "local_cli" { "local_cli" } else { "api" },
        "active_provider_id": active_pid,
        "active_model": active_model,
        "local_command": local_cmd,
        "local_model": local_model,
        "reasoning_effort": effort,
        "is_admin": auth.role == "admin",
        "env_fallback": {
            "configured": env_configured,
            "url": s.cfg.kunaiproxy_url,
            "model": s.cfg.kunaiproxy_model,
        },
        "providers": providers,
    })))
}

#[derive(Deserialize)]
pub struct UpdateAiSettingsReq {
    pub mode: Option<String>,
    pub active_provider_id: Option<String>,
    pub active_model: Option<String>,
    pub local_command: Option<String>,
    pub local_model: Option<String>,
    pub reasoning_effort: Option<String>,
}

pub async fn update_settings(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<UpdateAiSettingsReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let (cur_mode, cur_pid, cur_model, cur_lcmd, cur_lm, cur_eff) =
        load_tenant_ai_settings_row(&s, &auth.tenant_id).await?;
    let mode = req.mode.unwrap_or(cur_mode);
    let mode = if mode == "local_cli" { "local_cli" } else { "api" };
    let local_command = req.local_command.unwrap_or(cur_lcmd).trim().to_string();
    let local_model = req.local_model.unwrap_or(cur_lm).trim().to_string();
    let reasoning_effort = req
        .reasoning_effort
        .unwrap_or(cur_eff)
        .trim()
        .to_string();
    let active_provider_id = req.active_provider_id.unwrap_or(cur_pid).trim().to_string();
    let active_model = req.active_model.unwrap_or(cur_model).trim().to_string();

    if mode == "local_cli" {
        auth.require("admin")?;
        if !local_command.is_empty() && canonical_local_cli(&local_command).is_none() {
            return Err(AppError::bad("仅支持白名单本地 CLI：codex / claude / agy / gemini / ollama"));
        }
    }
    if !active_provider_id.is_empty() {
        let exists = sqlx::query("SELECT id FROM ai_provider WHERE id = $1 AND tenant_id = $2")
            .bind(&active_provider_id)
            .bind(&auth.tenant_id)
            .fetch_optional(&s.db)
            .await?
            .is_some();
        if !exists {
            return Err(AppError::bad("指定的模型提供商不存在"));
        }
    }
    if !reasoning_effort.is_empty() && normalize_reasoning_effort(&reasoning_effort).is_none() {
        return Err(AppError::bad("推理强度仅支持 low / medium / high / xhigh / max"));
    }

    upsert_tenant_ai_settings(
        &s,
        &auth.tenant_id,
        mode,
        &active_provider_id,
        &active_model,
        &local_command,
        &local_model,
        &reasoning_effort,
    )
    .await?;
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "ai.settings.update",
        "ai_settings",
        &auth.tenant_id,
        "ok",
        &format!("mode={mode} provider={active_provider_id} cli={local_command}"),
    )
    .await;
    get_settings(State(s), auth).await
}

#[derive(Deserialize)]
pub struct ProviderReq {
    pub name: String,
    pub kind: Option<String>,
    pub base_url: String,
    pub api_key: Option<String>,
    pub clear_api_key: Option<bool>,
    pub default_model: Option<String>,
    pub models: Option<Vec<String>>,
    pub context_window: Option<i64>,
    pub timeout_secs: Option<i64>,
    pub multi_modal: Option<bool>,
    pub custom_headers: Option<BTreeMap<String, String>>,
    pub set_active: Option<bool>,
}

pub async fn create_provider(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<ProviderReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(AppError::bad("请填写提供商名称"));
    }
    let _ = validate_base_url(&req.base_url).map_err(AppError::bad)?;
    let kind = req.kind.unwrap_or_else(|| "openai".into()).trim().to_string();
    let base_url = req.base_url.trim().trim_end_matches('/').to_string();
    let api_key = req.api_key.unwrap_or_default().trim().to_string();
    let api_key_ct = if api_key.is_empty() {
        String::new()
    } else {
        crypto::seal(&s.key, &api_key).map_err(AppError::internal)?
    };
    let default_model = req.default_model.unwrap_or_default().trim().to_string();
    let mut models = req.models.unwrap_or_default();
    if !default_model.is_empty() {
        models.insert(0, default_model.clone());
    }
    let models = dedup_models(models);
    let context_window = req.context_window.unwrap_or(128_000).clamp(4096, 2_000_000);
    let timeout_secs = req.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS as i64).clamp(0, 600);
    let multi_modal = if req.multi_modal.unwrap_or(false) { 1i64 } else { 0i64 };
    let custom_headers_json =
        seal_custom_headers(&s.key, &req.custom_headers.unwrap_or_default(), None)
            .map_err(AppError::bad)?;
    let id = db::new_id();
    let now = db::now_ts();
    sqlx::query(
        "INSERT INTO ai_provider (id, tenant_id, name, kind, base_url, api_key_ciphertext, default_model, models_json, context_window, timeout_secs, multi_modal, custom_headers_json, created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)",
    )
    .bind(&id)
    .bind(&auth.tenant_id)
    .bind(name)
    .bind(&kind)
    .bind(&base_url)
    .bind(&api_key_ct)
    .bind(&default_model)
    .bind(serde_json::to_string(&models).unwrap_or_else(|_| "[]".into()))
    .bind(context_window)
    .bind(timeout_secs)
    .bind(multi_modal)
    .bind(&custom_headers_json)
    .bind(&now)
    .bind(&now)
    .execute(&s.db)
    .await?;

    let (cur_mode, cur_pid, cur_model, cur_lcmd, cur_lm, cur_eff) =
        load_tenant_ai_settings_row(&s, &auth.tenant_id).await?;
    let should_activate = req.set_active.unwrap_or(false) || (cur_mode == "api" && cur_pid.is_empty());
    if should_activate {
        upsert_tenant_ai_settings(
            &s,
            &auth.tenant_id,
            "api",
            &id,
            &default_model,
            &cur_lcmd,
            &cur_lm,
            &cur_eff,
        )
        .await?;
    } else if cur_pid.is_empty() && cur_model.is_empty() {
        // Keep current mode untouched if local_cli was explicitly enabled.
    }

    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "ai.provider.create", "ai_provider", &id, "ok", name).await;
    let row = sqlx::query("SELECT * FROM ai_provider WHERE id = $1").bind(&id).fetch_one(&s.db).await?;
    Ok(Json(provider_row_public(&row)))
}

pub async fn update_provider(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ProviderReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let existing = sqlx::query("SELECT * FROM ai_provider WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(|| AppError::not_found("模型提供商不存在"))?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(AppError::bad("请填写提供商名称"));
    }
    let _ = validate_base_url(&req.base_url).map_err(AppError::bad)?;
    let kind = req.kind.unwrap_or_else(|| db::col_str(&existing, "kind")).trim().to_string();
    let base_url = req.base_url.trim().trim_end_matches('/').to_string();
    let incoming_key = req.api_key.unwrap_or_default().trim().to_string();
    let api_key_ct = if req.clear_api_key.unwrap_or(false) {
        String::new()
    } else if incoming_key.is_empty() {
        db::col_str(&existing, "api_key_ciphertext")
    } else {
        crypto::seal(&s.key, &incoming_key).map_err(AppError::internal)?
    };
    let default_model = req.default_model.unwrap_or_default().trim().to_string();
    let mut models = req.models.unwrap_or_default();
    if !default_model.is_empty() {
        models.insert(0, default_model.clone());
    }
    let models = dedup_models(models);
    let context_window = req.context_window.unwrap_or_else(|| db::col_i64(&existing, "context_window")).clamp(4096, 2_000_000);
    let timeout_secs = req.timeout_secs.unwrap_or_else(|| db::col_i64(&existing, "timeout_secs")).clamp(0, 600);
    let multi_modal = match req.multi_modal {
        Some(v) => if v { 1i64 } else { 0i64 },
        None => db::col_i64(&existing, "multi_modal"),
    };
    let existing_headers = db::col_str(&existing, "custom_headers_json");
    let custom_headers_json = match req.custom_headers {
        Some(map) => seal_custom_headers(&s.key, &map, Some(&existing_headers)).map_err(AppError::bad)?,
        None => existing_headers,
    };

    sqlx::query(
        "UPDATE ai_provider SET name=$1, kind=$2, base_url=$3, api_key_ciphertext=$4, default_model=$5, models_json=$6, context_window=$7, timeout_secs=$8, multi_modal=$9, custom_headers_json=$10, updated_at=$11
         WHERE id=$12 AND tenant_id=$13",
    )
    .bind(name)
    .bind(&kind)
    .bind(&base_url)
    .bind(&api_key_ct)
    .bind(&default_model)
    .bind(serde_json::to_string(&models).unwrap_or_else(|_| "[]".into()))
    .bind(context_window)
    .bind(timeout_secs)
    .bind(multi_modal)
    .bind(&custom_headers_json)
    .bind(db::now_ts())
    .bind(&id)
    .bind(&auth.tenant_id)
    .execute(&s.db)
    .await?;

    if req.set_active.unwrap_or(false) {
        let (_, _, _, cur_lcmd, cur_lm, cur_eff) =
            load_tenant_ai_settings_row(&s, &auth.tenant_id).await?;
        upsert_tenant_ai_settings(&s, &auth.tenant_id, "api", &id, &default_model, &cur_lcmd, &cur_lm, &cur_eff).await?;
    } else {
        let (cur_mode, cur_pid, cur_model, cur_lcmd, cur_lm, cur_eff) =
            load_tenant_ai_settings_row(&s, &auth.tenant_id).await?;
        if cur_mode == "api" && cur_pid == id && !default_model.is_empty() && cur_model != default_model {
            upsert_tenant_ai_settings(&s, &auth.tenant_id, "api", &id, &default_model, &cur_lcmd, &cur_lm, &cur_eff).await?;
        }
    }

    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "ai.provider.update", "ai_provider", &id, "ok", name).await;
    let row = sqlx::query("SELECT * FROM ai_provider WHERE id = $1").bind(&id).fetch_one(&s.db).await?;
    Ok(Json(provider_row_public(&row)))
}

pub async fn delete_provider(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let r = sqlx::query("DELETE FROM ai_provider WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::not_found("模型提供商不存在"));
    }
    let (cur_mode, cur_pid, _, cur_lcmd, cur_lm, cur_eff) =
        load_tenant_ai_settings_row(&s, &auth.tenant_id).await?;
    if cur_pid == id {
        let next = sqlx::query("SELECT id, default_model FROM ai_provider WHERE tenant_id = $1 ORDER BY created_at ASC LIMIT 1")
            .bind(&auth.tenant_id)
            .fetch_optional(&s.db)
            .await?;
        let (next_id, next_model) = match next {
            Some(nr) => (db::col_str(&nr, "id"), db::col_str(&nr, "default_model")),
            None => (String::new(), String::new()),
        };
        upsert_tenant_ai_settings(&s, &auth.tenant_id, &cur_mode, &next_id, &next_model, &cur_lcmd, &cur_lm, &cur_eff).await?;
    }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "ai.provider.delete", "ai_provider", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn duplicate_provider(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let src = sqlx::query("SELECT * FROM ai_provider WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(|| AppError::not_found("模型提供商不存在"))?;
    let new_id = db::new_id();
    let now = db::now_ts();
    let name = format!("{} (副本)", db::col_str(&src, "name"));
    sqlx::query(
        "INSERT INTO ai_provider (id, tenant_id, name, kind, base_url, api_key_ciphertext, default_model, models_json, context_window, timeout_secs, multi_modal, custom_headers_json, created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)",
    )
    .bind(&new_id)
    .bind(&auth.tenant_id)
    .bind(&name)
    .bind(db::col_str(&src, "kind"))
    .bind(db::col_str(&src, "base_url"))
    .bind(db::col_str(&src, "api_key_ciphertext"))
    .bind(db::col_str(&src, "default_model"))
    .bind(db::col_str(&src, "models_json"))
    .bind(db::col_i64(&src, "context_window"))
    .bind(db::col_i64(&src, "timeout_secs"))
    .bind(db::col_i64(&src, "multi_modal"))
    .bind(db::col_str(&src, "custom_headers_json"))
    .bind(&now)
    .bind(&now)
    .execute(&s.db)
    .await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "ai.provider.duplicate", "ai_provider", &new_id, "ok", &name).await;
    let row = sqlx::query("SELECT * FROM ai_provider WHERE id = $1").bind(&new_id).fetch_one(&s.db).await?;
    Ok(Json(provider_row_public(&row)))
}

#[derive(Deserialize)]
pub struct ProbeProviderReq {
    pub provider_id: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub timeout_secs: Option<i64>,
    pub custom_headers: Option<BTreeMap<String, String>>,
    pub persist_models: Option<bool>,
}

pub async fn probe_provider(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<ProbeProviderReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let saved = if let Some(pid) = req.provider_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        load_provider_resolved(&s, &auth.tenant_id, pid).await.map_err(AppError::bad)?
    } else {
        None
    };

    let base_url = req
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .or_else(|| saved.as_ref().map(|p| p.base_url.clone()))
        .ok_or_else(|| AppError::bad("请填写服务地址"))?;
    let _ = validate_base_url(&base_url).map_err(AppError::bad)?;

    let can_reuse_saved = saved
        .as_ref()
        .is_some_and(|p| same_api_endpoint(&p.base_url, &base_url));

    let incoming_key = req.api_key.unwrap_or_default().trim().to_string();
    let api_key = if !incoming_key.is_empty() {
        incoming_key
    } else if can_reuse_saved {
        saved.as_ref().map(|p| p.api_key.clone()).unwrap_or_default()
    } else {
        String::new()
    };

    let mut headers = BTreeMap::new();
    if let Some(incoming_headers) = req.custom_headers {
        for (k, v) in incoming_headers {
            let name = k.trim();
            if name.is_empty() {
                continue;
            }
            if v.trim().is_empty() {
                if can_reuse_saved {
                    if let Some(old_val) = saved.as_ref().and_then(|p| {
                        p.custom_headers
                            .iter()
                            .find(|(ek, _)| ek.eq_ignore_ascii_case(name))
                            .map(|(_, ev)| ev.clone())
                    }) {
                        headers.insert(name.to_string(), old_val);
                    } else {
                        return Err(AppError::bad(format!("请填写自定义请求头「{name}」的值")));
                    }
                } else {
                    return Err(AppError::bad("服务地址已变更，请重新填写自定义请求头的值"));
                }
            } else {
                headers.insert(name.to_string(), v);
            }
        }
    } else if can_reuse_saved {
        if let Some(p) = &saved {
            headers = p.custom_headers.clone();
        }
    }

    let timeout_secs = req
        .timeout_secs
        .map(|t| t.max(0) as u64)
        .or_else(|| saved.as_ref().map(|p| p.timeout_secs))
        .unwrap_or(20);

    let (models, elapsed_ms) = fetch_models_from_provider(&base_url, &api_key, &headers, timeout_secs)
        .await
        .map_err(AppError::bad)?;
    if req.persist_models.unwrap_or(false) && can_reuse_saved {
        if let Some(p) = &saved {
            let mut merged = Vec::new();
            if !p.default_model.trim().is_empty() {
                merged.push(p.default_model.trim().to_string());
            }
            merged.extend(models.iter().cloned());
            let merged = dedup_models(merged);
            let _ = sqlx::query(
                "UPDATE ai_provider SET models_json = $1, updated_at = $2 WHERE id = $3 AND tenant_id = $4",
            )
            .bind(serde_json::to_string(&merged).unwrap_or_else(|_| "[]".into()))
            .bind(db::now_ts())
            .bind(&p.id)
            .bind(&auth.tenant_id)
            .execute(&s.db)
            .await;
        }
    }
    Ok(Json(json!({
        "ok": true,
        "models": models,
        "count": models.len(),
        "elapsed_ms": elapsed_ms,
    })))
}

#[derive(Deserialize)]
pub struct LocalCliQuery {
    pub enrich: Option<String>,
}

pub async fn list_local_clis(
    auth: Auth,
    Query(q): Query<LocalCliQuery>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let enrich = matches!(q.enrich.as_deref(), Some("1") | Some("true"));
    let items = discover_local_clis(enrich).await;
    Ok(Json(json!({ "items": items })))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_urls_normalize_cleanly() {
        assert_eq!(models_endpoint_url("https://api.openai.com"), "https://api.openai.com/v1/models");
        assert_eq!(models_endpoint_url("https://api.openai.com/v1/"), "https://api.openai.com/v1/models");
        assert_eq!(models_endpoint_url("https://api.deepseek.com/chat/completions"), "https://api.deepseek.com/v1/models");
        assert_eq!(models_endpoint_url("https://generativelanguage.googleapis.com/v1beta/openai"), "https://generativelanguage.googleapis.com/v1beta/openai/models");
        assert_eq!(chat_completions_url("http://localhost:11434/v1"), "http://localhost:11434/v1/chat/completions");
        assert_eq!(chat_completions_url("http://127.0.0.1:18888"), "http://127.0.0.1:18888/v1/chat/completions");
        assert_eq!(chat_completions_url("https://api.openai.com/v1/models"), "https://api.openai.com/v1/chat/completions");
    }

    #[test]
    fn same_endpoint_prevents_secret_exfiltration() {
        assert!(same_api_endpoint("https://api.openai.com/v1", "https://api.openai.com:443/v1/"));
        assert!(same_api_endpoint("http://localhost:11434/v1/", "http://localhost:11434/v1"));
        assert!(!same_api_endpoint("https://api.openai.com/v1", "https://evil.example.com/v1"));
        assert!(!same_api_endpoint("https://api.openai.com/v1", "http://api.openai.com/v1"));
        assert!(!same_api_endpoint("http://127.0.0.1:8080/v1", "http://127.0.0.1:9090/v1"));
    }

    #[test]
    fn custom_header_validation_blocks_system_headers() {
        let mut h = BTreeMap::new();
        h.insert("Authorization".into(), "Bearer evil".into());
        assert!(validate_custom_headers(&h, false).is_err());

        h.clear();
        h.insert("X-Tenant-Id".into(), "team-a".into());
        assert!(validate_custom_headers(&h, false).is_ok());
    }

    #[test]
    fn extract_workflow_yaml_prefers_yaml_block() {
        let md = "说明文字\n```bash\necho hi\n```\n```yaml\nname: 示例\njobs:\n  build:\n    steps:\n      - run: echo ok\n```\n结束";
        let y = extract_workflow_yaml(md).expect("should extract yaml");
        assert!(y.contains("name: 示例"));
        assert!(y.contains("jobs:"));
    }

    #[test]
    fn parse_cli_model_lists() {
        let agy_out = "Fetching...\nclaude-sonnet-4-5-high\tClaude Sonnet 4.5 (High)\nclaude-sonnet-4-5-low\tClaude Sonnet 4.5 (Low)\ngemini-2.5-pro  Gemini 2.5 Pro\n";
        let agy = parse_agy_models(agy_out);
        assert_eq!(agy.len(), 2);
        assert_eq!(agy[0].id, "claude-sonnet-4-5");
        assert_eq!(agy[0].label, "Claude Sonnet 4.5");
        assert_eq!(agy[0].effort_levels.as_deref(), Some(&["low".to_string(), "high".to_string()][..]));

        let ollama_out = "NAME ID SIZE MODIFIED\nqwen2.5-coder:7b abc123 4.7GB 2 days ago\nllama3.2:3b def456 2.0GB 1 week ago\n";
        let ollama = parse_ollama_list(ollama_out);
        assert_eq!(ollama.len(), 2);
        assert_eq!(ollama[0].id, "qwen2.5-coder:7b");
    }

    #[test]
    fn allowlist_rejects_arbitrary_commands() {
        assert!(canonical_local_cli("claude").is_some());
        assert!(canonical_local_cli("/usr/local/bin/codex").is_some());
        assert!(canonical_local_cli("bash -c id").is_none());
        assert!(canonical_local_cli("rm").is_none());
    }

    #[test]
    fn parse_diagnosis_json_handles_fenced_and_plain_fallback() {
        let fenced = "```json\n{\"category\":\"依赖\",\"summary\":\"Maven 私服连接超时\",\"root_cause\":\"settings.xml 未配置内网镜像\",\"suggestions\":[\"检查网络\",\"配置镜像源\"]}\n```";
        let (cat, sum, rc, sugs) = parse_diagnosis_json(fenced);
        assert_eq!(cat, "依赖");
        assert_eq!(sum, "Maven 私服连接超时");
        assert!(rc.contains("settings.xml"));
        assert_eq!(sugs.len(), 2);

        let plain = "权限不足，无法写入 /opt/app\n请检查执行用户权限。";
        let (cat2, sum2, rc2, sugs2) = parse_diagnosis_json(plain);
        assert_eq!(cat2, "综合分析");
        assert!(sum2.contains("权限不足"));
        assert!(rc2.contains("/opt/app"));
        assert!(sugs2.is_empty());
    }

    #[test]
    fn resolve_chat_mode_isolates_non_admin_from_local_cli() {
        assert_eq!(resolve_chat_mode(false, None, "local_cli"), Ok("api"));
        assert_eq!(resolve_chat_mode(false, Some("api"), "local_cli"), Ok("api"));
        assert!(resolve_chat_mode(false, Some("local_cli"), "local_cli").is_err());
        assert!(resolve_chat_mode(false, Some("local_cli"), "api").is_err());
        assert_eq!(resolve_chat_mode(true, None, "local_cli"), Ok("local_cli"));
        assert_eq!(resolve_chat_mode(true, Some("api"), "local_cli"), Ok("api"));
        assert_eq!(resolve_chat_mode(true, Some("local_cli"), "api"), Ok("local_cli"));
    }
}
