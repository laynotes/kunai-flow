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

// ─────────────── Server-Side Local CLI Discovery & Execution (Admin-Only) ───────────────

#[derive(Clone, Debug, Serialize)]
pub struct LocalCliModel {
    pub id: String,
    pub label: String,
    pub effort_levels: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LocalCliOption {
    pub label: &'static str,
    pub command: &'static str,
    pub installed: bool,
    pub path: Option<String>,
    pub default_model: Option<String>,
    pub default_effort: Option<String>,
    pub models: Vec<LocalCliModel>,
    pub effort_levels: Vec<String>,
    pub supports_effort: bool,
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn canonical_local_cli(raw: &str) -> Option<(&'static str, &'static str)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let first = trimmed.split_whitespace().next().unwrap_or(trimmed);
    let base = Path::new(first)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(first)
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .to_ascii_lowercase();
    ALLOWED_LOCAL_CLIS
        .iter()
        .copied()
        .find(|(_, cmd)| cmd.eq_ignore_ascii_case(&base))
}

fn augmented_cli_path() -> OsString {
    let mut parts: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut push = |p: PathBuf| {
        if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
            parts.push(p);
        }
    };
    if let Some(existing) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&existing) {
            push(p);
        }
    }
    if let Some(home) = home_dir() {
        push(home.join(".local/bin"));
        push(home.join(".cargo/bin"));
        push(home.join(".npm-global/bin"));
    }
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        push(PathBuf::from(extra));
    }
    std::env::join_paths(parts).unwrap_or_default()
}

fn find_executable(cmd: &str, path: &OsStr) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        let candidate = dir.join(cmd);
        if candidate.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = candidate.metadata() {
                    if meta.permissions().mode() & 0o111 != 0 {
                        return Some(candidate);
                    }
                }
            }
            #[cfg(not(unix))]
            {
                return Some(candidate);
            }
        }
    }
    None
}

fn canonical_effort_list(efforts: &HashSet<&'static str>) -> Vec<String> {
    EFFORT_ORDER
        .iter()
        .copied()
        .filter(|level| efforts.contains(level))
        .map(str::to_owned)
        .collect()
}

fn push_unique_cli_model(
    models: &mut Vec<LocalCliModel>,
    id: impl AsRef<str>,
    label: impl AsRef<str>,
    effort_levels: Option<Vec<String>>,
) {
    let id = id.as_ref().trim();
    if id.is_empty() || models.iter().any(|m| m.id == id) {
        return;
    }
    let label = label.as_ref().trim();
    models.push(LocalCliModel {
        id: id.to_owned(),
        label: if label.is_empty() { id } else { label }.to_owned(),
        effort_levels,
    });
}

fn parse_toml_top_level_string(contents: &str, target_key: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            break;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != target_key {
            continue;
        }
        let val = val.trim();
        let unquoted = if let Some(rest) = val.strip_prefix('"') {
            rest.split('"').next().unwrap_or_default()
        } else if let Some(rest) = val.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or_default()
        } else {
            val.split('#').next().unwrap_or_default().trim()
        };
        let cleaned = unquoted.trim();
        if !cleaned.is_empty() {
            return Some(cleaned.to_owned());
        }
    }
    None
}

fn read_json_object(path: &Path) -> Option<Map<String, Value>> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&raw).ok()?.as_object().cloned()
}

fn split_agy_model_effort(id: &str) -> (&str, Option<&'static str>) {
    let lower = id.to_ascii_lowercase();
    for (suffix, canonical) in [
        ("-xhigh", "xhigh"),
        ("-medium", "medium"),
        ("-high", "high"),
        ("-low", "low"),
        ("-max", "max"),
    ] {
        if lower.ends_with(suffix) && id.len() > suffix.len() {
            return (&id[..id.len() - suffix.len()], Some(canonical));
        }
    }
    (id, None)
}

fn strip_ansi_csi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            while let Some(&next) = chars.peek() {
                chars.next();
                if ('\x40'..='\x7e').contains(&next) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn strip_label_effort_suffix(label: &str, effort: &str) -> String {
    let trimmed = label.trim();
    if let Some(open) = trimmed.rfind('(') {
        if trimmed.ends_with(')') {
            let inner = trimmed[open + 1..trimmed.len() - 1].trim();
            if normalize_reasoning_effort(inner) == Some(effort) {
                return trimmed[..open].trim().to_owned();
            }
        }
    }
    trimmed.to_owned()
}

pub fn parse_agy_models(output: &str) -> Vec<LocalCliModel> {
    let mut models: Vec<LocalCliModel> = Vec::new();
    for raw_line in output.lines() {
        let segment = raw_line.rsplit('\r').next().unwrap_or(raw_line);
        let cleaned = strip_ansi_csi(segment);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() || trimmed.starts_with("Fetching") || trimmed.starts_with("Error:") {
            continue;
        }
        let Some((raw_id, raw_label)) = trimmed.split_once('\t').or_else(|| trimmed.split_once("  ")) else {
            continue;
        };
        let id = raw_id.trim();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
        {
            continue;
        }
        let (base_id, maybe_effort) = split_agy_model_effort(id);
        let clean_label = match maybe_effort {
            Some(eff) => strip_label_effort_suffix(raw_label, eff),
            None => raw_label.trim().to_owned(),
        };
        let clean_label = if clean_label.is_empty() {
            base_id.to_owned()
        } else {
            clean_label
        };
        if let Some(existing) = models.iter_mut().find(|m| m.id == base_id) {
            if let Some(eff) = maybe_effort {
                let levels = existing.effort_levels.get_or_insert_with(Vec::new);
                if !levels.iter().any(|l| l == eff) {
                    levels.push(eff.to_owned());
                }
            }
        } else {
            let levels = maybe_effort.into_iter().map(str::to_owned).collect::<Vec<_>>();
            models.push(LocalCliModel {
                id: base_id.to_owned(),
                label: clean_label,
                effort_levels: Some(levels),
            });
        }
    }
    for m in &mut models {
        if let Some(levels) = &mut m.effort_levels {
            levels.sort_by_key(|l| EFFORT_ORDER.iter().position(|&k| k == l).unwrap_or(usize::MAX));
            levels.dedup();
        }
    }
    models
}

pub fn parse_ollama_list(output: &str) -> Vec<LocalCliModel> {
    let mut models = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let name = trimmed.split_whitespace().next().unwrap_or_default();
        if name.is_empty() || name.eq_ignore_ascii_case("NAME") {
            continue;
        }
        push_unique_cli_model(&mut models, name, name, None);
    }
    models
}

fn discover_codex_dir(dir: &Path) -> (Option<String>, Option<String>, Vec<LocalCliModel>, Vec<String>) {
    let config_toml = std::fs::read_to_string(dir.join("config.toml")).unwrap_or_default();
    let default_model = parse_toml_top_level_string(&config_toml, "model");
    let default_effort = parse_toml_top_level_string(&config_toml, "model_reasoning_effort")
        .and_then(|r| normalize_reasoning_effort(&r).map(str::to_owned));
    let catalog = std::fs::read_to_string(dir.join("models_cache.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    let mut entries: Vec<(i64, usize, LocalCliModel)> = Vec::new();
    let mut all_efforts: HashSet<&'static str> = HashSet::new();
    if let Some(items) = catalog.as_ref().and_then(|v| v.get("models")).and_then(Value::as_array) {
        for (idx, item) in items.iter().enumerate() {
            let Some(slug) = item.get("slug").or_else(|| item.get("id")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let vis = item.get("visibility").and_then(Value::as_str).map(str::trim);
            if vis.is_some_and(|v| v != "list") && default_model.as_deref() != Some(slug) {
                continue;
            }
            let label = item.get("display_name").or_else(|| item.get("displayName")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(slug);
            let priority = item.get("priority").and_then(Value::as_i64).unwrap_or(i64::MAX);
            let model_efforts = item.get("supported_reasoning_levels").and_then(Value::as_array).map(|arr| {
                let mut per = HashSet::new();
                for l in arr {
                    if let Some(e) = l.get("effort").and_then(Value::as_str).and_then(normalize_reasoning_effort) {
                        all_efforts.insert(e);
                        per.insert(e);
                    }
                }
                canonical_effort_list(&per)
            });
            entries.push((priority, idx, LocalCliModel { id: slug.into(), label: label.into(), effort_levels: model_efforts }));
        }
    }
    entries.sort_by_key(|(p, i, _)| (*p, *i));
    let mut models = Vec::new();
    for (_, _, m) in entries {
        push_unique_cli_model(&mut models, m.id, m.label, m.effort_levels);
    }
    if let Some(def) = &default_model {
        if !models.iter().any(|m| m.id == *def) {
            models.insert(0, LocalCliModel { id: def.clone(), label: def.clone(), effort_levels: None });
        }
    }
    let mut efforts = canonical_effort_list(&all_efforts);
    if efforts.is_empty() {
        efforts = ["low", "medium", "high"].into_iter().map(str::to_owned).collect();
    }
    (default_model, default_effort, models, efforts)
}

fn discover_claude_dir(dir: &Path) -> (Option<String>, Option<String>, Vec<LocalCliModel>, Vec<String>) {
    let mut merged = read_json_object(&dir.join("settings.json")).unwrap_or_default();
    if let Some(local) = read_json_object(&dir.join("settings.local.json")) {
        for k in ["model", "effortLevel"] {
            if let Some(v) = local.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                merged.insert(k.into(), Value::String(v.to_owned()));
            }
        }
        if let Some(arr) = local.get("availableModels").filter(|v| v.is_array()) {
            merged.insert("availableModels".into(), arr.clone());
        }
        if let Some(lenv) = local.get("env").and_then(Value::as_object) {
            let entry = merged.entry("env").or_insert_with(|| Value::Object(Map::new()));
            if let Some(base) = entry.as_object_mut() {
                for (k, v) in lenv {
                    base.insert(k.clone(), v.clone());
                }
            }
        }
    }
    let env = merged.get("env").and_then(Value::as_object);
    let env_str = |k: &str| env.and_then(|m| m.get(k)).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let default_model = merged.get("model").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
        .or_else(|| env_str("ANTHROPIC_MODEL"));
    let default_effort = merged.get("effortLevel").and_then(Value::as_str).and_then(normalize_reasoning_effort)
        .or_else(|| env_str("CLAUDE_CODE_EFFORT_LEVEL").as_deref().and_then(normalize_reasoning_effort))
        .map(str::to_owned);
    let mut models = Vec::new();
    if let Some(items) = merged.get("availableModels").and_then(Value::as_array) {
        for item in items {
            if let Some(id) = item.as_str() {
                push_unique_cli_model(&mut models, id, id, None);
            } else if let Some(id) = item.get("id").or_else(|| item.get("name")).and_then(Value::as_str) {
                let lbl = item.get("displayName").or_else(|| item.get("display_name")).or_else(|| item.get("label")).and_then(Value::as_str).unwrap_or(id);
                push_unique_cli_model(&mut models, id, lbl, None);
            }
        }
    }
    let has_custom = !models.is_empty() || env_str("ANTHROPIC_MODEL").is_some();
    if let Some(def) = &default_model {
        push_unique_cli_model(&mut models, def, def, None);
    }
    for k in ["ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_SMALL_FAST_MODEL"] {
        if let Some(m) = env_str(k) {
            push_unique_cli_model(&mut models, &m, &m, None);
        }
    }
    if !has_custom {
        for (id, lbl) in [("sonnet", "Claude Sonnet"), ("opus", "Claude Opus"), ("haiku", "Claude Haiku")] {
            push_unique_cli_model(&mut models, id, lbl, None);
        }
    }
    let efforts = ["low", "medium", "high", "xhigh", "max"].into_iter().map(str::to_owned).collect();
    (default_model, default_effort, models, efforts)
}

fn discover_gemini_dir(dir: &Path) -> (Option<String>, Vec<LocalCliModel>) {
    let settings = read_json_object(&dir.join("settings.json"))
        .or_else(|| read_json_object(&dir.join("config").join("settings.json")));
    let default_model = settings.as_ref().and_then(|m| {
        m.get("model").and_then(|v| {
            v.as_str().or_else(|| v.get("name").and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
        })
    });
    let mut models = Vec::new();
    if let Some(def) = &default_model {
        push_unique_cli_model(&mut models, def, def, None);
    }
    for id in ["gemini-2.5-pro", "gemini-2.5-flash", "gemini-2.5-flash-lite"] {
        push_unique_cli_model(&mut models, id, id, None);
    }
    (default_model, models)
}

fn discover_agy_dir(dir: &Path) -> (Option<String>, Option<String>, Vec<String>) {
    let settings = read_json_object(&dir.join("settings.json"));
    let default_model = settings.as_ref().and_then(|m| {
        m.get("model").or_else(|| m.get("defaultModel")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
    });
    let default_effort = settings.as_ref().and_then(|m| {
        m.get("effort").or_else(|| m.get("effortLevel")).or_else(|| m.get("reasoningEffort")).and_then(Value::as_str).and_then(normalize_reasoning_effort).map(str::to_owned)
    });
    let efforts = ["low", "medium", "high", "xhigh"].into_iter().map(str::to_owned).collect();
    (default_model, default_effort, efforts)
}

async fn discover_local_clis(enrich: bool) -> Vec<LocalCliOption> {
    let path = augmented_cli_path();
    let home = home_dir();
    let mut out = Vec::new();
    for &(label, cmd) in ALLOWED_LOCAL_CLIS {
        let exe = find_executable(cmd, &path);
        let installed = exe.is_some();
        let mut opt = LocalCliOption {
            label,
            command: cmd,
            installed,
            path: exe.as_ref().map(|p| p.to_string_lossy().into_owned()),
            default_model: None,
            default_effort: None,
            models: Vec::new(),
            effort_levels: Vec::new(),
            supports_effort: matches!(cmd, "codex" | "claude" | "agy"),
        };
        if let Some(h) = &home {
            match cmd {
                "codex" => {
                    let (dm, de, ms, es) = discover_codex_dir(&h.join(".codex"));
                    opt.default_model = dm; opt.default_effort = de; opt.models = ms; opt.effort_levels = es;
                }
                "claude" => {
                    let (dm, de, ms, es) = discover_claude_dir(&h.join(".claude"));
                    opt.default_model = dm; opt.default_effort = de; opt.models = ms; opt.effort_levels = es;
                }
                "agy" => {
                    let (dm, de, es) = discover_agy_dir(&h.join(".agy"));
                    opt.default_model = dm; opt.default_effort = de; opt.effort_levels = es;
                    if enrich {
                        if let Some(ref exec) = exe {
                            let mut command = Command::new(exec);
                            command.arg("models").env("PATH", &path).stdin(Stdio::null()).kill_on_drop(true);
                            if let Ok(Ok(res)) = tokio::time::timeout(Duration::from_secs(10), command.output()).await {
                                if res.status.success() {
                                    let mut ms = parse_agy_models(&String::from_utf8_lossy(&res.stdout));
                                    if ms.is_empty() {
                                        ms = parse_agy_models(&String::from_utf8_lossy(&res.stderr));
                                    }
                                    if !ms.is_empty() {
                                        if let Ok(mut cache) = AGY_MODEL_EFFORTS.lock() {
                                            for m in &ms {
                                                if let Some(lv) = &m.effort_levels {
                                                    cache.insert(m.id.clone(), lv.clone());
                                                }
                                            }
                                        }
                                        opt.models = ms;
                                    }
                                }
                            }
                        }
                    }
                }
                "gemini" => {
                    let (dm, ms) = discover_gemini_dir(&h.join(".gemini"));
                    opt.default_model = dm; opt.models = ms;
                }
                "ollama" => {
                    if enrich {
                        if let Some(ref exec) = exe {
                            let mut command = Command::new(exec);
                            command.arg("list").env("PATH", &path).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
                            if let Ok(Ok(res)) = tokio::time::timeout(Duration::from_secs(2), command.output()).await {
                                if res.status.success() {
                                    opt.models = parse_ollama_list(&String::from_utf8_lossy(&res.stdout));
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        out.push(opt);
    }
    out
}

fn agy_allowed_efforts(base_model: &str) -> Vec<String> {
    if base_model.is_empty() {
        return Vec::new();
    }
    if let Ok(cache) = AGY_MODEL_EFFORTS.lock() {
        if let Some(levels) = cache.get(base_model) {
            return levels.clone();
        }
    }
    let lower = base_model.to_ascii_lowercase();
    if lower.contains("orchestrator") {
        Vec::new()
    } else if lower.starts_with("claude-") || lower.contains("carbon") {
        ["low", "medium", "high"].into_iter().map(str::to_owned).collect()
    } else {
        ["low", "medium", "high", "xhigh"].into_iter().map(str::to_owned).collect()
    }
}

fn clamp_effort(requested: &str, allowed: &[String]) -> Option<&'static str> {
    if allowed.is_empty() {
        return None;
    }
    let req = normalize_reasoning_effort(requested)?;
    if allowed.iter().any(|l| l == req) {
        return Some(req);
    }
    let rank = |l: &str| EFFORT_ORDER.iter().position(|&k| k == l).unwrap_or(usize::MAX);
    let req_rank = rank(req);
    allowed
        .iter()
        .filter_map(|l| normalize_reasoning_effort(l))
        .filter(|&l| rank(l) <= req_rank)
        .max_by_key(|&l| rank(l))
        .or_else(|| allowed.iter().filter_map(|l| normalize_reasoning_effort(l)).min_by_key(|&l| rank(l)))
}

fn is_transient_agy_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    let preflight = lower.contains("eligibility check failed")
        || lower.contains("loadcodeassist")
        || lower.contains("fetchavailablemodels");
    let drop = lower.contains(": eof")
        || lower.contains("unexpected eof")
        || lower.contains("connection reset")
        || lower.contains("broken pipe")
        || lower.contains("tls handshake timeout")
        || lower.contains("context deadline exceeded");
    preflight && drop
}

async fn read_error_tail(mut stderr: ChildStderr) -> std::io::Result<Vec<u8>> {
    let mut tail = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stderr.read(&mut chunk).await?;
        if n == 0 {
            return Ok(tail);
        }
        let excess = (tail.len() + n).saturating_sub(STDERR_LIMIT);
        tail.drain(..excess);
        tail.extend_from_slice(&chunk[..n]);
    }
}

async fn run_local_cli_once(
    exe: &Path,
    args: &[String],
    path: &OsStr,
    stdin_payload: &str,
    tx: Option<&mpsc::Sender<StreamEvt>>,
) -> Result<String, (bool /* retryable */, String)> {
    let mut command = Command::new(exe);
    command
        .args(args)
        .env("PATH", path)
        .stdin(if stdin_payload.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|err| {
        if args.iter().any(|a| a.starts_with("--print=")) && matches!(err.raw_os_error(), Some(7) | Some(206)) {
            return (false, "本地 CLI 命令行参数过长，请新建会话或关闭画布上下文后重试".into());
        }
        (false, format!("无法启动本地 CLI「{}」: {err}", exe.display()))
    })?;
    let stdin = child.stdin.take();
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let stderr_pipe = child.stderr.take().expect("piped stderr");
    let payload = stdin_payload.to_string();
    let mut stdout = Vec::new();
    let (write_res, (), stderr) = tokio::try_join!(
        async move {
            let res = if let Some(mut input) = stdin {
                input.write_all(payload.as_bytes()).await
            } else {
                Ok(())
            };
            Ok::<std::io::Result<()>, (bool, String)>(res)
        },
        async {
            let mut buf = [0u8; 2048];
            let mut emitted = 0usize;
            loop {
                let n = stdout_pipe.read(&mut buf).await.map_err(|e| (false, e.to_string()))?;
                if n == 0 {
                    break;
                }
                stdout.extend_from_slice(&buf[..n]);
                if stdout.len() > RESPONSE_LIMIT {
                    return Err((false, "本地 CLI 回复超过 1MB 上限".into()));
                }
                if let Some(tx) = tx {
                    let slice = &stdout[emitted..];
                    match std::str::from_utf8(slice) {
                        Ok(valid) if !valid.is_empty() => {
                            let _ = tx.send(StreamEvt::Delta(valid.to_string())).await;
                            emitted = stdout.len();
                        }
                        Err(err) if err.valid_up_to() > 0 => {
                            if let Ok(valid) = std::str::from_utf8(&slice[..err.valid_up_to()]) {
                                let _ = tx.send(StreamEvt::Delta(valid.to_string())).await;
                            }
                            emitted += err.valid_up_to();
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        },
        async {
            read_error_tail(stderr_pipe).await.map_err(|e| (false, e.to_string()))
        }
    )?;
    let status = child.wait().await.map_err(|e| (false, e.to_string()))?;
    if !status.success() {
        let err_text = String::from_utf8_lossy(&stderr).trim().to_string();
        let stdout_empty = String::from_utf8_lossy(&stdout).trim().is_empty();
        let retryable = stdout_empty && is_transient_agy_error(&err_text);
        return Err((retryable, format!("本地 CLI 退出（{status}）: {}", err_text.chars().take(400).collect::<String>())));
    }
    write_res.map_err(|e| (false, e.to_string()))?;
    let reply = String::from_utf8_lossy(&stdout).trim().to_string();
    if reply.is_empty() {
        return Err((false, "本地 CLI 未返回任何内容，请检查登录状态与模型配置".into()));
    }
    Ok(reply)
}

async fn run_local_cli(
    raw_cmd: &str,
    model: &str,
    effort: &str,
    prompt: &str,
    tx: Option<&mpsc::Sender<StreamEvt>>,
) -> Result<String, String> {
    let (_, tool) = canonical_local_cli(raw_cmd)
        .ok_or_else(|| "不支持的本地 CLI 命令；仅允许白名单：codex / claude / agy / gemini / ollama".to_string())?;
    let path = augmented_cli_path();
    let exe = find_executable(tool, &path)
        .ok_or_else(|| format!("服务端未找到本地 CLI「{tool}」"))?;
    let model = model.trim();
    let effort = normalize_reasoning_effort(effort).unwrap_or_default();

    let mut args: Vec<String> = Vec::new();
    let mut stdin_payload = prompt.to_string();
    match tool {
        "codex" => {
            args.push("exec".into());
            if !model.is_empty() {
                args.extend(["-m".into(), model.to_owned()]);
            }
            if !effort.is_empty() {
                args.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
            }
            args.extend(["--sandbox".into(), "read-only".into(), "--skip-git-repo-check".into(), "-".into()]);
        }
        "claude" => {
            args.extend(["-p".into(), "--tools".into(), String::new(), "--strict-mcp-config".into()]);
            if !model.is_empty() {
                args.extend(["--model".into(), model.to_owned()]);
            }
            if !effort.is_empty() {
                args.extend(["--effort".into(), effort.to_owned()]);
            }
        }
        "agy" => {
            let (base_model, suffix_effort) = split_agy_model_effort(model);
            args.extend(["--disable-slash-commands".into(), "--output-format".into(), "text".into(), "--sandbox".into()]);
            if !base_model.is_empty() {
                args.extend(["--model".into(), base_model.to_owned()]);
            }
            let req_effort = if !effort.is_empty() { effort } else { suffix_effort.unwrap_or_default() };
            if !req_effort.is_empty() {
                let allowed = agy_allowed_efforts(base_model);
                if let Some(clamped) = clamp_effort(req_effort, &allowed) {
                    args.extend(["--effort".into(), clamped.to_owned()]);
                }
            }
            args.push(format!("--print={prompt}"));
            stdin_payload.clear();
        }
        "gemini" => {
            args.extend(["--approval-mode".into(), "default".into(), "-p".into(), "Respond to the input on stdin.".into()]);
            if !model.is_empty() {
                args.extend(["-m".into(), model.to_owned()]);
            }
        }
        "ollama" => {
            let m = if model.is_empty() { "qwen2.5-coder:7b" } else { model };
            args.extend(["run".into(), m.to_owned()]);
        }
        _ => return Err("不支持的本地 CLI".into()),
    }

    let max_attempts = if tool == "agy" { 3 } else { 1 };
    let fut = async {
        for attempt in 1..=max_attempts {
            match run_local_cli_once(&exe, &args, &path, &stdin_payload, tx).await {
                Ok(text) => return Ok(text),
                Err((true, _)) if attempt < max_attempts => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                Err((_, msg)) => return Err(msg),
            }
        }
        Err("本地 CLI 执行失败".into())
    };
    tokio::time::timeout(CLI_TIMEOUT, fut)
        .await
        .map_err(|_| "本地 CLI 执行超时（180 秒）".to_string())?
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
    let trace_id = crate::call_logs::new_ai_trace_id();
    let started = std::time::Instant::now();
    let (mode, active_pid, active_model, local_cmd, local_model, effort) =
        load_tenant_ai_settings_row(state, tenant_id)
            .await
            .unwrap_or_else(|_| ("api".into(), String::new(), String::new(), String::new(), String::new(), String::new()));

    let in_tokens = estimate_tokens(system_prompt) + estimate_tokens(user_prompt);
    let req_detail = format!("system:\n{system_prompt}\n\nuser:\n{user_prompt}");

    if mode == "local_cli" && !local_cmd.trim().is_empty() {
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

// ─────────────── Workflow Context Builder & YAML Preview ───────────────

pub fn extract_workflow_yaml(markdown: &str) -> Option<String> {
    let mut best_tagged: Option<String> = None;
    let mut best_plain: Option<String> = None;
    let mut rest = markdown;
    while let Some(open_idx) = rest.find("```") {
        let after_ticks = &rest[open_idx + 3..];
        let Some(nl_idx) = after_ticks.find('\n') else {
            break;
        };
        let lang = after_ticks[..nl_idx].trim().to_ascii_lowercase();
        let body_start = &after_ticks[nl_idx + 1..];
        let Some(close_idx) = body_start.find("```") else {
            break;
        };
        let body = body_start[..close_idx].trim();
        let looks_like_wf = body.contains("\njobs:")
            || body.starts_with("jobs:")
            || body.contains("\nsteps:")
            || body.starts_with("steps:");
        if looks_like_wf {
            if matches!(lang.as_str(), "yaml" | "yml") {
                best_tagged = Some(body.to_string());
            } else if lang.is_empty() {
                best_plain = Some(body.to_string());
            }
        }
        rest = &body_start[close_idx + 3..];
    }
    best_tagged.or(best_plain)
}

async fn build_workflow_preview(
    s: &Arc<AppState>,
    tenant_id: &str,
    yaml: &str,
) -> (Option<Value>, Option<Value>) {
    let wf_name = crate::workflow::yaml_workflow_name(yaml).unwrap_or_else(|| "工作流".into());
    let inputs = crate::workflow::yaml_dispatch_inputs(yaml);
    let jobs_res = crate::workflow::yaml_to_workflow_jobs(yaml);
    let summary = match jobs_res {
        Ok(jobs) => {
            let total_steps: usize = jobs.iter().map(|j| j.steps.len()).sum();
            let job_items: Vec<Value> = jobs
                .iter()
                .map(|j| {
                    let step_items: Vec<Value> = j
                        .steps
                        .iter()
                        .map(|st| {
                            json!({
                                "name": st.get("name").and_then(Value::as_str).unwrap_or("步骤"),
                                "kind": st.get("kind").and_then(Value::as_str).unwrap_or("shell"),
                            })
                        })
                        .collect();
                    json!({
                        "key": if j.key.is_empty() { "main" } else { &j.key },
                        "name": j.name,
                        "target": if j.target.is_empty() { "local" } else { &j.target },
                        "server": j.server,
                        "needs": j.needs,
                        "steps": step_items,
                    })
                })
                .collect();
            Some(json!({
                "name": wf_name,
                "jobs_count": jobs.len(),
                "steps_count": total_steps,
                "inputs_count": inputs.len(),
                "inputs": inputs.iter().filter_map(|i| i.get("key").and_then(Value::as_str)).collect::<Vec<_>>(),
                "jobs": job_items,
            }))
        }
        Err(err) => {
            return (
                None,
                Some(json!({
                    "ok": false,
                    "errors": [format!("YAML 解析失败: {err}")],
                    "warnings": [],
                    "levels": [],
                    "job_stages": [],
                    "toolchain_report": [],
                    "steps_count": 0,
                    "jobs_count": 0
                })),
            );
        }
    };
    let dry_run = match evaluate_dry_run(
        s,
        tenant_id,
        DryRunReq {
            yaml: Some(yaml.to_string()),
            ..Default::default()
        },
    )
    .await
    {
        Ok(v) => Some(v),
        Err(e) => Some(json!({
            "ok": false,
            "errors": [e.msg],
            "warnings": [],
            "levels": [],
            "job_stages": [],
            "toolchain_report": [],
            "steps_count": 0,
            "jobs_count": 0
        })),
    };
    (summary, dry_run)
}

async fn build_workflow_system_prompt(
    s: &Arc<AppState>,
    tenant_id: &str,
    project_id: &str,
    workflow_name: &str,
    current_yaml: &str,
) -> String {
    let mut sections = Vec::new();
    sections.push(
        "你是 KunAIFlow（鲲流）的工作流编排 AI 助手。请始终用简洁清晰的中文回答。\n\
当用户要求创建、生成、修改或修复工作流时，请在回复中输出 **恰好一个** 完整可直接应用的 ```yaml ... ``` 代码块。\n\
绝对不要伪造不存在的 GitHub Actions（例如 actions/checkout@v4），也不要编造环境中不存在的 server_id 或 action_id。\n\
如果只是回答概念问题或用户尚未给出足够信息，可直接文字说明并简要追问。"
            .to_string(),
    );

    sections.push(
        "## KunAIFlow YAML 规范（必须严格遵守）\n\
顶层结构：\n\
- `name`: 工作流名称\n\
- `on.workflow_dispatch.inputs`: 可选，手动触发参数，每项支持 `key`, `description`/`label`, `type`(string/text/textarea/number/boolean/choice), `required`, `default`, `options`\n\
- `jobs.<job_key>`: 每个分支包含：\n\
  - `name`: 分支中文名\n\
  - `target`: `local` | `docker` | `ssh` | `agent`\n\
  - `server`: target 为 `ssh` 时填服务器 id/名称；target 为 `agent` 时填探针 id 或 `label:标签1,标签2`\n\
  - `needs`: 上游分支 job_key 数组（自动形成并行/串行拓扑）\n\
  - `checkout`: 可选 bool（false 表示免拉代码）\n\
  - `checkout_mode`: 可选 `server` | `node`\n\
  - `toolchain`: 可选对象，如 `{ jdk: \"17\", maven: \"3.9\", node: \"20\", rust: \"stable\", go: \"1.23\" }`\n\
  - `env`: 可选对象，引用凭据写法为 `MY_TOKEN: \"cred:凭据名\"`\n\
  - `artifacts`: 可选数组，如 `[\"target/*.jar\", \"dist/*\"]`\n\
  - `steps`: 步骤数组\n\
步骤（9 类节点）：\n\
1. `shell`：直接写 `run: <命令>`，可选 `shell: bash|powershell|pwsh|cmd`\n\
2. `deploy`：`uses: deploy`，`with: { cmd: \"<脚本>\" }`，可选 `shell`\n\
3. `upload`：`uses: kunai/upload`，`with: { server_id: \"<真实服务器ID>\", local: \"dist/*\", remote_dir: \"/opt/app\" }`\n\
4. `health_check`：`uses: health-check`，`with: { url: \"http://...\", services: [\"app\"] }`\n\
5. `run_tests`：`uses: api-test`，`with: { base_url: \"http://...\" }`\n\
6. `ai_api_test`：`uses: ai-test`，`with: { openapi: \"openapi.yaml\", base_url: \"http://...\" }`\n\
7. `ui_test`：`uses: ui-test`，`with: { script: \"tests/smoke.spec.ts\" }`\n\
8. `remote_action`：`uses: remote-action`，`with: { action_id: \"<真实探针动作ID>\", ...参数 }`\n\
9. `approval`：`uses: approval`，`with: { approvers: [\"用户名\"] }`（留空=任意管理员审批）\n\
步骤通用字段：`name`, `if`（如 `inputs.ENV == 'prod'`、`success()`、`always()`）, `timeout`(秒), `retries`, `continueOnError`。\n\
变量语法：触发入参 `${inputs.KEY}`，环境变量 `${{ env.KEY }}`。"
            .to_string(),
    );

    let mut env_lines = Vec::new();
    if !workflow_name.trim().is_empty() {
        env_lines.push(format!("- 当前工作流名称：{}", workflow_name.trim()));
    }
    if !project_id.trim().is_empty() {
        if let Ok(Some(p)) = sqlx::query(
            "SELECT name, repo_url, local_dir, default_branch, checkout_mode, note FROM project WHERE id = $1 AND tenant_id = $2",
        )
        .bind(project_id)
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await
        {
            env_lines.push(format!(
                "- 所属项目：{} | 默认分支: {} | 源码拉取默认: {} | 仓库: {} | 本地目录: {}{}",
                db::col_str(&p, "name"),
                db::col_str(&p, "default_branch"),
                db::col_str(&p, "checkout_mode"),
                db::col_str(&p, "repo_url"),
                db::col_str(&p, "local_dir"),
                {
                    let note = db::col_str(&p, "note");
                    if note.trim().is_empty() { String::new() } else { format!(" | 备注: {note}") }
                }
            ));
        }
    }

    if let Ok(servers) = sqlx::query(
        "SELECT id, name, protocol, host, remote_dir FROM server WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 40",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !servers.is_empty() {
            let list: Vec<String> = servers
                .iter()
                .map(|r| {
                    format!(
                        "  - id=`{}` name=`{}` proto=`{}` host=`{}` remote_dir=`{}`",
                        db::col_str(r, "id"),
                        db::col_str(r, "name"),
                        db::col_str(r, "protocol"),
                        db::col_str(r, "host"),
                        db::col_str(r, "remote_dir")
                    )
                })
                .collect();
            env_lines.push(format!("- 可用服务器（不含密码）：\n{}", list.join("\n")));
        }
    }

    if let Ok(agents) = sqlx::query(
        "SELECT id, name, status, os, arch, labels_json, security_mode, capabilities_json FROM agent WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 30",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !agents.is_empty() {
            let mut list = Vec::new();
            for r in &agents {
                let id = db::col_str(r, "id");
                let live_online = s.agents.is_online(&id).await;
                let live_caps = s.agents.get_capabilities(&id).await;
                let db_status = db::col_str(r, "status");
                let status = if db_status == "disabled" {
                    "disabled"
                } else if live_online {
                    "online"
                } else {
                    "offline"
                };
                let labels: Vec<String> =
                    serde_json::from_str(&db::col_str(r, "labels_json")).unwrap_or_default();
                let caps: Value = live_caps
                    .and_then(|c| serde_json::to_value(c).ok())
                    .unwrap_or_else(|| {
                        serde_json::from_str(&db::col_str(r, "capabilities_json"))
                            .unwrap_or(json!({}))
                    });
                let plugins: Vec<String> = caps
                    .get("plugins")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .flat_map(|p| {
                                let pid = p.get("id").and_then(Value::as_str).unwrap_or("");
                                p.get("actions")
                                    .and_then(Value::as_array)
                                    .map(|acts| {
                                        acts.iter()
                                            .filter_map(|a| {
                                                a.get("id")
                                                    .and_then(Value::as_str)
                                                    .map(|aid| format!("{pid}:{aid}"))
                                            })
                                            .collect::<Vec<_>>()
                                    })
                                    .unwrap_or_default()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let tcs: Vec<String> = caps
                    .get("toolchains")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|t| {
                                let tool = t.get("tool").and_then(Value::as_str)?;
                                let ver = t.get("version").and_then(Value::as_str).unwrap_or("");
                                Some(format!("{tool}:{ver}"))
                            })
                            .take(12)
                            .collect()
                    })
                    .unwrap_or_default();
                list.push(format!(
                    "  - id=`{id}` name=`{}` status={status} os={}/{} mode={} labels=[{}] toolchains=[{}] plugin_actions=[{}]",
                    db::col_str(r, "name"),
                    db::col_str(r, "os"),
                    db::col_str(r, "arch"),
                    db::col_str(r, "security_mode"),
                    labels.join(","),
                    tcs.join(","),
                    plugins.join(",")
                ));
            }
            env_lines.push(format!("- 可用探针节点 (agent)：\n{}", list.join("\n")));
        }
    }

    if let Ok(creds) = sqlx::query(
        "SELECT name, kind FROM credential WHERE tenant_id = $1 ORDER BY updated_at DESC LIMIT 40",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !creds.is_empty() {
            let list: Vec<String> = creds
                .iter()
                .map(|r| format!("{}({})", db::col_str(r, "name"), db::col_str(r, "kind")))
                .collect();
            env_lines.push(format!("- 可引用凭据名称（不含密文）：{}", list.join(", ")));
        }
    }

    if let Ok(members) = sqlx::query(
        "SELECT u.username, m.role FROM tenant_member m JOIN app_user u ON u.id = m.user_id WHERE m.tenant_id = $1 ORDER BY u.username LIMIT 30",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !members.is_empty() {
            let list: Vec<String> = members
                .iter()
                .map(|r| format!("{}({})", db::col_str(r, "username"), db::col_str(r, "role")))
                .collect();
            env_lines.push(format!("- 团队成员（用于 approval.approvers）：{}", list.join(", ")));
        }
    }

    if let Ok(tcs) = sqlx::query(
        "SELECT tool, path FROM toolchain_install WHERE tenant_id = $1 AND server_id = '' ORDER BY tool LIMIT 30",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !tcs.is_empty() {
            let list: Vec<String> = tcs
                .iter()
                .map(|r| format!("{}:{}", db::col_str(r, "tool"), db::col_str(r, "path")))
                .collect();
            env_lines.push(format!("- 本机已登记工具链路径：{}", list.join(", ")));
        }
    }

    if !env_lines.is_empty() {
        sections.push(format!("## 当前租户真实环境资源\n{}", env_lines.join("\n")));
    }
    if !current_yaml.trim().is_empty() {
        let capped: String = current_yaml.chars().take(24_000).collect();
        sections.push(format!(
            "## 当前画布工作流 YAML（增量修改时请保留无关分支和步骤）\n```yaml\n{capped}\n```"
        ));
    }

    sections.join("\n\n")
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

// ─────────────── Chat Sessions & Messages ───────────────

#[derive(Deserialize)]
pub struct SessionListQuery {
    pub pipeline_id: Option<String>,
    pub q: Option<String>,
}

pub async fn list_sessions(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Query(query): Query<SessionListQuery>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let pid = query.pipeline_id.unwrap_or_default().trim().to_string();
    let keyword = query.q.unwrap_or_default().trim().to_lowercase();
    let rows = if pid.is_empty() {
        sqlx::query("SELECT * FROM ai_chat_session WHERE tenant_id = $1 ORDER BY updated_at DESC LIMIT 80")
            .bind(&auth.tenant_id)
            .fetch_all(&s.db)
            .await?
    } else {
        sqlx::query("SELECT * FROM ai_chat_session WHERE tenant_id = $1 AND pipeline_id = $2 ORDER BY updated_at DESC LIMIT 80")
            .bind(&auth.tenant_id)
            .bind(&pid)
            .fetch_all(&s.db)
            .await?
    };
    let mut out = Vec::new();
    for r in &rows {
        let title = db::col_str(r, "title");
        if !keyword.is_empty() && !title.to_lowercase().contains(&keyword) {
            continue;
        }
        out.push(db::row_json(
            r,
            &["id", "pipeline_id", "project_id", "title", "provider_label", "model", "created_at", "updated_at"],
        ));
    }
    Ok(Json(Value::Array(out)))
}

#[derive(Deserialize)]
pub struct CreateSessionReq {
    pub pipeline_id: Option<String>,
    pub project_id: Option<String>,
    pub title: Option<String>,
}

pub async fn create_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<CreateSessionReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let id = db::new_id();
    let now = db::now_ts();
    let title = req.title.unwrap_or_default().trim().to_string();
    let title = if title.is_empty() { "新对话".to_string() } else { title.chars().take(120).collect() };
    sqlx::query(
        "INSERT INTO ai_chat_session (id, tenant_id, pipeline_id, project_id, user_id, title, provider_label, model, created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,'','',$7,$8)",
    )
    .bind(&id)
    .bind(&auth.tenant_id)
    .bind(req.pipeline_id.unwrap_or_default().trim())
    .bind(req.project_id.unwrap_or_default().trim())
    .bind(&auth.user_id)
    .bind(&title)
    .bind(&now)
    .bind(&now)
    .execute(&s.db)
    .await?;
    let row = sqlx::query("SELECT * FROM ai_chat_session WHERE id = $1").bind(&id).fetch_one(&s.db).await?;
    Ok(Json(db::row_json(
        &row,
        &["id", "pipeline_id", "project_id", "title", "provider_label", "model", "created_at", "updated_at"],
    )))
}

pub async fn get_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let sess = sqlx::query("SELECT * FROM ai_chat_session WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(|| AppError::not_found("会话不存在"))?;
    let msgs = sqlx::query("SELECT * FROM ai_chat_message WHERE session_id = $1 AND tenant_id = $2 ORDER BY seq ASC")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_all(&s.db)
        .await?;
    let mut messages = Vec::with_capacity(msgs.len());
    for m in &msgs {
        let yaml = db::col_str(m, "workflow_yaml");
        let dry_run: Option<Value> = {
            let raw = db::col_str(m, "dry_run_json");
            if raw.trim().is_empty() { None } else { serde_json::from_str(&raw).ok() }
        };
        let workflow_summary = if !yaml.trim().is_empty() {
            crate::workflow::yaml_to_workflow_jobs(&yaml).ok().map(|jobs| {
                let inputs = crate::workflow::yaml_dispatch_inputs(&yaml);
                json!({
                    "name": crate::workflow::yaml_workflow_name(&yaml).unwrap_or_else(|| "工作流".into()),
                    "jobs_count": jobs.len(),
                    "steps_count": jobs.iter().map(|j| j.steps.len()).sum::<usize>(),
                    "inputs_count": inputs.len(),
                    "inputs": inputs.iter().filter_map(|i| i.get("key").and_then(Value::as_str)).collect::<Vec<_>>(),
                    "jobs": jobs.iter().map(|j| json!({
                        "key": if j.key.is_empty() { "main" } else { &j.key },
                        "name": j.name,
                        "target": if j.target.is_empty() { "local" } else { &j.target },
                        "server": j.server,
                        "needs": j.needs,
                        "steps": j.steps.iter().map(|st| json!({
                            "name": st.get("name").and_then(Value::as_str).unwrap_or("步骤"),
                            "kind": st.get("kind").and_then(Value::as_str).unwrap_or("shell"),
                        })).collect::<Vec<_>>(),
                    })).collect::<Vec<_>>(),
                })
            })
        } else {
            None
        };
        messages.push(json!({
            "id": db::col_str(m, "id"),
            "seq": db::col_i64(m, "seq"),
            "role": db::col_str(m, "role"),
            "content": db::col_str(m, "content"),
            "workflow_yaml": yaml,
            "workflow_summary": workflow_summary,
            "dry_run": dry_run,
            "trace_id": db::col_str(m, "trace_id"),
            "created_at": db::col_str(m, "created_at"),
        }));
    }
    Ok(Json(json!({
        "session": db::row_json(&sess, &["id", "pipeline_id", "project_id", "title", "provider_label", "model", "created_at", "updated_at"]),
        "messages": messages,
    })))
}

#[derive(Deserialize)]
pub struct UpdateSessionReq {
    pub title: String,
}

pub async fn update_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateSessionReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let title: String = req.title.trim().chars().take(120).collect();
    if title.is_empty() {
        return Err(AppError::bad("标题不能为空"));
    }
    let r = sqlx::query("UPDATE ai_chat_session SET title = $1, updated_at = $2 WHERE id = $3 AND tenant_id = $4")
        .bind(&title)
        .bind(db::now_ts())
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::not_found("会话不存在"));
    }
    Ok(Json(json!({ "ok": true, "title": title })))
}

pub async fn delete_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("DELETE FROM ai_chat_message WHERE session_id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await?;
    sqlx::query("DELETE FROM ai_chat_session WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

// ─────────────── Workflow Preview & SSE Chat ───────────────

#[derive(Deserialize)]
pub struct PreviewYamlReq {
    pub yaml: String,
}

pub async fn workflow_preview(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<PreviewYamlReq>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let (summary, dry_run) = build_workflow_preview(&s, &auth.tenant_id, &req.yaml).await;
    Ok(Json(json!({
        "workflow_summary": summary,
        "dry_run": dry_run,
    })))
}

#[derive(Deserialize)]
pub struct WorkflowChatReq {
    pub session_id: Option<String>,
    pub pipeline_id: Option<String>,
    pub project_id: Option<String>,
    pub workflow_name: Option<String>,
    pub current_yaml: Option<String>,
    pub include_context: Option<bool>,
    pub message: String,
    pub mode: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub local_command: Option<String>,
    pub local_model: Option<String>,
    pub reasoning_effort: Option<String>,
}

struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum ChatTarget {
    Api(ResolvedApiProvider, String),
    LocalCli { cmd: String, model: String, effort: String, label: String },
}

pub async fn workflow_chat(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<WorkflowChatReq>,
) -> ApiResult<Response> {
    auth.require("member")?;
    let user_msg = req.message.trim().to_string();
    if user_msg.is_empty() {
        return Err(AppError::bad("消息内容不能为空"));
    }

    let (saved_mode, saved_pid, saved_model, saved_lcmd, saved_lm, saved_eff) =
        load_tenant_ai_settings_row(&s, &auth.tenant_id).await?;
    let mode = req
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&saved_mode);

    let target = if mode == "local_cli" {
        auth.require("admin")?;
        let cmd = req
            .local_command
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&saved_lcmd)
            .to_string();
        let (lbl, canon) = canonical_local_cli(&cmd)
            .ok_or_else(|| AppError::bad("请先在「AI 模型配置」中选择有效的本地 CLI"))?;
        let lm = req
            .local_model
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&saved_lm)
            .to_string();
        let eff = req
            .reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&saved_eff)
            .to_string();
        ChatTarget::LocalCli {
            cmd: canon.to_string(),
            model: lm,
            effort: eff,
            label: format!("本地 CLI · {lbl}"),
        }
    } else {
        let pid = req
            .provider_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&saved_pid);
        let mut resolved = if !pid.is_empty() {
            load_provider_resolved(&s, &auth.tenant_id, pid).await.map_err(AppError::bad)?
        } else {
            None
        };
        if resolved.is_none() {
            if let Ok(Some(first)) = sqlx::query("SELECT id FROM ai_provider WHERE tenant_id = $1 ORDER BY created_at ASC LIMIT 1")
                .bind(&auth.tenant_id)
                .fetch_optional(&s.db)
                .await
            {
                resolved = load_provider_resolved(&s, &auth.tenant_id, &db::col_str(&first, "id"))
                    .await
                    .map_err(AppError::bad)?;
            }
        }
        if let Some(p) = resolved {
            let model = req
                .model
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .or_else(|| (!saved_model.trim().is_empty() && saved_pid == p.id).then(|| saved_model.clone()))
                .or_else(|| (!p.default_model.trim().is_empty()).then(|| p.default_model.clone()))
                .or_else(|| p.models.first().cloned())
                .ok_or_else(|| AppError::bad("当前提供商尚未设置模型，请先在「AI 模型配置」中选择模型"))?;
            ChatTarget::Api(p, model)
        } else {
            let (p, m) = resolve_kunaiproxy_fallback(&s, &auth.tenant_id)
                .await
                .map_err(AppError::bad)?;
            ChatTarget::Api(p, m)
        }
    };

    let (provider_label, model_label) = match &target {
        ChatTarget::Api(p, m) => (p.name.clone(), m.clone()),
        ChatTarget::LocalCli { cmd, model, label, .. } => (
            label.clone(),
            if model.is_empty() { format!("{cmd} (默认)") } else { model.clone() },
        ),
    };

    let pipeline_id = req.pipeline_id.unwrap_or_default().trim().to_string();
    let project_id = req.project_id.unwrap_or_default().trim().to_string();
    let now = db::now_ts();
    let (session_id, session_title) = if let Some(sid) = req.session_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        let sess = sqlx::query("SELECT id, title FROM ai_chat_session WHERE id = $1 AND tenant_id = $2")
            .bind(sid)
            .bind(&auth.tenant_id)
            .fetch_optional(&s.db)
            .await?
            .ok_or_else(|| AppError::not_found("会话不存在"))?;
        let mut title = db::col_str(&sess, "title");
        if title == "新对话" {
            title = user_msg.chars().take(28).collect();
        }
        sqlx::query("UPDATE ai_chat_session SET title = $1, provider_label = $2, model = $3, updated_at = $4 WHERE id = $5")
            .bind(&title)
            .bind(&provider_label)
            .bind(&model_label)
            .bind(&now)
            .bind(sid)
            .execute(&s.db)
            .await?;
        (sid.to_string(), title)
    } else {
        let sid = db::new_id();
        let title: String = user_msg.chars().take(28).collect();
        sqlx::query(
            "INSERT INTO ai_chat_session (id, tenant_id, pipeline_id, project_id, user_id, title, provider_label, model, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        )
        .bind(&sid)
        .bind(&auth.tenant_id)
        .bind(&pipeline_id)
        .bind(&project_id)
        .bind(&auth.user_id)
        .bind(&title)
        .bind(&provider_label)
        .bind(&model_label)
        .bind(&now)
        .bind(&now)
        .execute(&s.db)
        .await?;
        (sid, title)
    };

    let last_seq: i64 = sqlx::query("SELECT COALESCE(MAX(seq), 0) AS max_seq FROM ai_chat_message WHERE session_id = $1")
        .bind(&session_id)
        .fetch_one(&s.db)
        .await
        .map(|r| r.try_get::<i64, _>("max_seq").unwrap_or(0))
        .unwrap_or(0);
    let user_seq = last_seq + 1;
    let user_msg_id = db::new_id();
    sqlx::query(
        "INSERT INTO ai_chat_message (id, tenant_id, session_id, seq, role, content, workflow_yaml, dry_run_json, created_at)
         VALUES ($1,$2,$3,$4,'user',$5,'','',$6)",
    )
    .bind(&user_msg_id)
    .bind(&auth.tenant_id)
    .bind(&session_id)
    .bind(user_seq)
    .bind(&user_msg)
    .bind(&now)
    .execute(&s.db)
    .await?;

    let history_rows = sqlx::query(
        "SELECT role, content FROM ai_chat_message WHERE session_id = $1 AND tenant_id = $2 ORDER BY seq DESC LIMIT 20",
    )
    .bind(&session_id)
    .bind(&auth.tenant_id)
    .fetch_all(&s.db)
    .await?;
    let mut history: Vec<(String, String)> = history_rows
        .into_iter()
        .rev()
        .map(|r| (db::col_str(&r, "role"), db::col_str(&r, "content")))
        .collect();
    if history.is_empty() {
        history.push(("user".into(), user_msg.clone()));
    }

    let trace_id = crate::call_logs::new_ai_trace_id();
    let actor_name = auth.actor();
    let include_context = req.include_context.unwrap_or(true);
    let current_yaml = if include_context {
        req.current_yaml.unwrap_or_default()
    } else {
        String::new()
    };
    let ctx_started = std::time::Instant::now();
    let system_prompt = build_workflow_system_prompt(
        &s,
        &auth.tenant_id,
        &project_id,
        req.workflow_name.as_deref().unwrap_or(""),
        &current_yaml,
    )
    .await;
    let ctx_dur_ms = ctx_started.elapsed().as_millis() as i64;
    crate::call_logs::record_call(&s, crate::call_logs::RecordCallInput {
        tenant_id: auth.tenant_id.clone(),
        kind: "ai",
        trace_id: trace_id.clone(),
        seq: 1,
        direction: "outbound",
        client: "FlowEditor AI".into(),
        actor: actor_name.clone(),
        target: provider_label.clone(),
        action: "workflow.context".into(),
        model: model_label.clone(),
        transport: "internal".into(),
        status: "success",
        duration_ms: ctx_dur_ms,
        input_tokens: estimate_tokens(&system_prompt),
        summary: format!("构建上下文（携带画布={}，YAML {} 字符）", if include_context { "是" } else { "否" }, current_yaml.len()),
        request_detail: format!("pipeline_id={pipeline_id}\nproject_id={project_id}\ninclude_context={include_context}\nyaml_chars={}", current_yaml.len()),
        response_detail: format!("system_prompt_chars={}", system_prompt.chars().count()),
        ..Default::default()
    }).await;

    let (tx, mut rx) = mpsc::channel::<StreamEvt>(64);
    let tenant_id = auth.tenant_id.clone();
    let s_bg = s.clone();
    let sid_bg = session_id.clone();
    let assistant_seq = user_seq + 1;
    let assistant_msg_id = db::new_id();
    let amsg_id_bg = assistant_msg_id.clone();
    let trace_id_bg = trace_id.clone();
    let provider_label_bg = provider_label.clone();
    let model_label_bg = model_label.clone();
    let actor_bg = actor_name.clone();
    let user_msg_bg = user_msg.clone();

    let (result_tx, mut result_rx) = mpsc::channel::<Result<Value, String>>(1);

    let api_effort = req
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&saved_eff)
        .to_string();

    let join = tokio::spawn(async move {
        let llm_started = std::time::Instant::now();
        let transport_name = match &target {
            ChatTarget::Api(_, _) => "http-api",
            ChatTarget::LocalCli { .. } => "local-cli",
        };
        let prompt_chars_est: i64 = estimate_tokens(&system_prompt)
            + history.iter().map(|(_, c)| estimate_tokens(c)).sum::<i64>();
        let effort_note = if api_effort.is_empty() { "default" } else { api_effort.as_str() };
        let req_meta = format!(
            "transport={transport_name}\nprovider={provider_label_bg}\nmodel={model_label_bg}\neffort={effort_note}\nuser_message:\n{user_msg_bg}"
        );

        let llm_res = match target {
            ChatTarget::Api(provider, model) => {
                let mut msgs = Vec::with_capacity(history.len() + 1);
                msgs.push(json!({ "role": "system", "content": system_prompt }));
                for (role, content) in history {
                    let r = if role == "assistant" { "assistant" } else { "user" };
                    msgs.push(json!({ "role": r, "content": content }));
                }
                call_openai_chat(&provider, &model, msgs, true, (!api_effort.is_empty()).then_some(api_effort.as_str()), Some(&tx)).await
            }
            ChatTarget::LocalCli { cmd, model, effort, .. } => {
                let mut combined = format!("system:\n{system_prompt}\n\n");
                for (role, content) in history {
                    let r = if role == "assistant" { "assistant" } else { "user" };
                    combined.push_str(&format!("{r}:\n{content}\n\n"));
                }
                run_local_cli(&cmd, &model, &effort, &combined, Some(&tx))
                    .await
                    .map(|text| (text, String::new()))
            }
        };
        let llm_dur_ms = llm_started.elapsed().as_millis() as i64;

        match llm_res {
            Ok((content, reasoning)) => {
                let workflow_yaml = extract_workflow_yaml(&content).unwrap_or_default();
                let out_tokens = estimate_tokens(&content) + estimate_tokens(&reasoning);
                crate::call_logs::record_call(&s_bg, crate::call_logs::RecordCallInput {
                    tenant_id: tenant_id.clone(),
                    kind: "ai",
                    trace_id: trace_id_bg.clone(),
                    seq: 2,
                    direction: "outbound",
                    client: "FlowEditor AI".into(),
                    actor: actor_bg.clone(),
                    target: provider_label_bg.clone(),
                    action: "workflow.chat".into(),
                    model: model_label_bg.clone(),
                    transport: transport_name.into(),
                    status: "success",
                    duration_ms: llm_dur_ms,
                    input_tokens: prompt_chars_est,
                    output_tokens: out_tokens,
                    summary: if workflow_yaml.is_empty() {
                        format!("对话回复（{} 字符）", content.chars().count())
                    } else {
                        format!("生成工作流 YAML（{} 字符）", workflow_yaml.chars().count())
                    },
                    request_detail: req_meta,
                    response_detail: if reasoning.is_empty() {
                        content.clone()
                    } else {
                        format!("[reasoning: {} 字符]\n{content}", reasoning.chars().count())
                    },
                    ..Default::default()
                }).await;

                let (workflow_summary, dry_run) = if !workflow_yaml.is_empty() {
                    let dr_started = std::time::Instant::now();
                    let pair = build_workflow_preview(&s_bg, &tenant_id, &workflow_yaml).await;
                    let dr_dur_ms = dr_started.elapsed().as_millis() as i64;
                    let dr_ok = pair.1.as_ref().and_then(|v| v.get("ok")).and_then(Value::as_bool).unwrap_or(false);
                    let err_cnt = pair.1.as_ref().and_then(|v| v.get("errors")).and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    let warn_cnt = pair.1.as_ref().and_then(|v| v.get("warnings")).and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    crate::call_logs::record_call(&s_bg, crate::call_logs::RecordCallInput {
                        tenant_id: tenant_id.clone(),
                        kind: "ai",
                        trace_id: trace_id_bg.clone(),
                        seq: 3,
                        direction: "inbound",
                        client: "FlowEditor AI".into(),
                        actor: actor_bg.clone(),
                        target: provider_label_bg.clone(),
                        action: "workflow.dry_run".into(),
                        model: model_label_bg.clone(),
                        transport: "internal".into(),
                        status: if dr_ok { "success" } else { "failure" },
                        duration_ms: dr_dur_ms,
                        summary: if dr_ok {
                            format!("预检通过（{} 警告）", warn_cnt)
                        } else {
                            format!("预检失败（{} 错误，{} 警告）", err_cnt, warn_cnt)
                        },
                        request_detail: workflow_yaml.clone(),
                        response_detail: pair.1.as_ref().and_then(|v| serde_json::to_string_pretty(v).ok()).unwrap_or_default(),
                        ..Default::default()
                    }).await;
                    pair
                } else {
                    (None, None)
                };
                let dry_run_json = dry_run
                    .as_ref()
                    .and_then(|v| serde_json::to_string(v).ok())
                    .unwrap_or_default();
                let ts = db::now_ts();
                let _ = sqlx::query(
                    "INSERT INTO ai_chat_message (id, tenant_id, session_id, seq, role, content, workflow_yaml, dry_run_json, trace_id, created_at)
                     VALUES ($1,$2,$3,$4,'assistant',$5,$6,$7,$8,$9)",
                )
                .bind(&amsg_id_bg)
                .bind(&tenant_id)
                .bind(&sid_bg)
                .bind(assistant_seq)
                .bind(&content)
                .bind(&workflow_yaml)
                .bind(&dry_run_json)
                .bind(&trace_id_bg)
                .bind(&ts)
                .execute(&s_bg.db)
                .await;
                let _ = sqlx::query("UPDATE ai_chat_session SET updated_at = $1 WHERE id = $2")
                    .bind(&ts)
                    .bind(&sid_bg)
                    .execute(&s_bg.db)
                    .await;
                let _ = result_tx
                    .send(Ok(json!({
                        "message_id": amsg_id_bg,
                        "session_id": sid_bg,
                        "trace_id": trace_id_bg,
                        "content": content,
                        "reasoning": reasoning,
                        "workflow_yaml": workflow_yaml,
                        "workflow_summary": workflow_summary,
                        "dry_run": dry_run,
                    })))
                    .await;
                let _ = tx.send(StreamEvt::Done).await;
            }
            Err(err) => {
                let err_status = if err.contains("超时") || err.to_ascii_lowercase().contains("timeout") {
                    "timeout"
                } else {
                    "failure"
                };
                crate::call_logs::record_call(&s_bg, crate::call_logs::RecordCallInput {
                    tenant_id: tenant_id.clone(),
                    kind: "ai",
                    trace_id: trace_id_bg.clone(),
                    seq: 2,
                    direction: "outbound",
                    client: "FlowEditor AI".into(),
                    actor: actor_bg.clone(),
                    target: provider_label_bg.clone(),
                    action: "workflow.chat".into(),
                    model: model_label_bg.clone(),
                    transport: transport_name.into(),
                    status: err_status,
                    duration_ms: llm_dur_ms,
                    input_tokens: prompt_chars_est,
                    summary: err.clone(),
                    request_detail: req_meta,
                    response_detail: err.clone(),
                    ..Default::default()
                }).await;
                let _ = result_tx.send(Err(err.clone())).await;
                let _ = tx.send(StreamEvt::Error(err)).await;
            }
        }
    });

    let _guard = AbortOnDrop(join.abort_handle());
    let meta_payload = json!({
        "session_id": session_id,
        "title": session_title,
        "trace_id": trace_id,
        "provider_label": provider_label,
        "model": model_label,
        "user_message_id": user_msg_id,
        "assistant_message_id": assistant_msg_id,
    });

    let sse_stream = async_stream::stream! {
        let _keep_alive_guard = _guard;
        yield Ok::<Event, std::convert::Infallible>(Event::default().event("meta").data(meta_payload.to_string()));
        while let Some(evt) = rx.recv().await {
            match evt {
                StreamEvt::Reasoning(text) => {
                    yield Ok(Event::default().event("reasoning").data(json!({ "text": text }).to_string()));
                }
                StreamEvt::Delta(text) => {
                    yield Ok(Event::default().event("delta").data(json!({ "text": text }).to_string()));
                }
                StreamEvt::Done => {
                    if let Some(Ok(payload)) = result_rx.recv().await {
                        yield Ok(Event::default().event("done").data(payload.to_string()));
                    }
                    break;
                }
                StreamEvt::Error(err) => {
                    yield Ok(Event::default().event("error").data(json!({ "error": err }).to_string()));
                    break;
                }
            }
        }
    };

    let mut resp = Sse::new(sse_stream).keep_alive(KeepAlive::default()).into_response();
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp.headers_mut().insert(HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
    Ok(resp)
}

// ─────────────── Build Failure AI Root-Cause Diagnosis ───────────────

pub fn parse_diagnosis_json(raw: &str) -> (String, String, String, Vec<String>) {
    let trimmed = raw.trim();
    let candidate = if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let body_start = after.find('\n').map(|i| i + 1).unwrap_or(0);
        let body = &after[body_start..];
        if let Some(end) = body.find("```") {
            body[..end].trim()
        } else {
            body.trim()
        }
    } else if let (Some(l), Some(r)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if r > l { &trimmed[l..=r] } else { trimmed }
    } else {
        trimmed
    };

    if let Ok(v) = serde_json::from_str::<Value>(candidate) {
        let category = v.get("category").and_then(Value::as_str).unwrap_or("综合分析").trim().to_string();
        let summary = v.get("summary").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let root_cause = v.get("root_cause").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let suggestions: Vec<String> = v
            .get("suggestions")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if !summary.is_empty() || !root_cause.is_empty() {
            return (
                if category.is_empty() { "综合分析".into() } else { category },
                if summary.is_empty() { root_cause.lines().next().unwrap_or("构建失败诊断").to_string() } else { summary },
                if root_cause.is_empty() { trimmed.to_string() } else { root_cause },
                suggestions,
            );
        }
    }

    let first_line = trimmed
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("```"))
        .unwrap_or("已完成构建失败分析")
        .chars()
        .take(120)
        .collect::<String>();
    ("综合分析".into(), first_line, trimmed.to_string(), Vec::new())
}

fn diagnosis_row_to_json(r: &sqlx::postgres::PgRow) -> Value {
    let suggestions: Vec<String> = serde_json::from_str(&db::col_str(r, "suggestions_json")).unwrap_or_default();
    json!({
        "build_id": db::col_str(r, "build_id"),
        "trace_id": db::col_str(r, "trace_id"),
        "model": db::col_str(r, "model"),
        "category": db::col_str(r, "category"),
        "summary": db::col_str(r, "summary"),
        "root_cause": db::col_str(r, "root_cause"),
        "suggestions": suggestions,
        "raw_markdown": db::col_str(r, "raw_markdown"),
        "created_by": db::col_str(r, "created_by"),
        "created_at": db::col_str(r, "created_at"),
    })
}

pub async fn get_build_diagnosis(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let exists = sqlx::query("SELECT id FROM build WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::not_found("构建不存在"));
    }
    let row = sqlx::query("SELECT * FROM build_diagnosis WHERE build_id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?;
    Ok(Json(json!({ "diagnosis": row.as_ref().map(diagnosis_row_to_json) })))
}

#[derive(Deserialize, Default)]
pub struct DiagnoseBuildReq {
    pub force: Option<bool>,
}

pub async fn diagnose_build(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<DiagnoseBuildReq>>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let force = body.and_then(|b| b.force).unwrap_or(false);

    let brow = sqlx::query(
        "SELECT b.*, COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name,
                COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name
         FROM build b
         LEFT JOIN pipeline p ON p.id = b.pipeline_id
         LEFT JOIN project pr ON pr.id = b.project_id
         WHERE b.id = $1 AND b.tenant_id = $2",
    )
    .bind(&id)
    .bind(&auth.tenant_id)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::not_found("构建不存在"))?;

    if !force {
        if let Some(cached) = sqlx::query("SELECT * FROM build_diagnosis WHERE build_id = $1 AND tenant_id = $2")
            .bind(&id)
            .bind(&auth.tenant_id)
            .fetch_optional(&s.db)
            .await?
        {
            return Ok(Json(json!({ "diagnosis": diagnosis_row_to_json(&cached), "cached": true })));
        }
    }

    let steps_state: Vec<Value> = serde_json::from_str(&db::col_str(&brow, "steps_state")).unwrap_or_default();
    let failed_steps: Vec<String> = steps_state
        .iter()
        .filter(|st| st.get("status").and_then(Value::as_str) == Some("failed"))
        .filter_map(|st| st.get("name").and_then(Value::as_str).map(String::from))
        .collect();

    let mut log_rows = Vec::new();
    if let Some(first_failed) = failed_steps.first() {
        if let Ok(rows) = sqlx::query(
            "SELECT seq, stream, step_name, line FROM (
               SELECT seq, stream, step_name, line FROM build_log
               WHERE build_id = $1 AND step_name = $2 ORDER BY seq DESC LIMIT 120
             ) sub ORDER BY seq ASC",
        )
        .bind(&id)
        .bind(first_failed)
        .fetch_all(&s.db)
        .await
        {
            log_rows.extend(rows);
        }
    }
    if let Ok(tail_rows) = sqlx::query(
        "SELECT seq, stream, step_name, line FROM (
           SELECT seq, stream, step_name, line FROM build_log
           WHERE build_id = $1 ORDER BY seq DESC LIMIT 80
         ) sub ORDER BY seq ASC",
    )
    .bind(&id)
    .fetch_all(&s.db)
    .await
    {
        let mut seen: std::collections::HashSet<i64> = log_rows.iter().map(|r| db::col_i64(r, "seq")).collect();
        for r in tail_rows {
            if seen.insert(db::col_i64(&r, "seq")) {
                log_rows.push(r);
            }
        }
    }
    log_rows.sort_by_key(|r| db::col_i64(r, "seq"));
    let log_excerpt: String = log_rows
        .iter()
        .map(|r| {
            let st_name = db::col_str(r, "step_name");
            let line = db::col_str(r, "line");
            if st_name.is_empty() { line } else { format!("[{st_name}] {line}") }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let log_excerpt = crate::call_logs::sanitize_detail(&log_excerpt, 8000);

    let pipeline_name = db::col_str(&brow, "pipeline_name");
    let project_name = db::col_str(&brow, "project_name");
    let branch = db::col_str(&brow, "branch");
    let status_s = db::col_str(&brow, "status");
    let run_id = db::col_str(&brow, "run_id");
    let params_json = db::col_str(&brow, "params_json");

    let system_prompt = "你是资深的 CI/CD 与 SRE 故障诊断专家。请根据构建元数据与失败日志给出简洁、准确、可执行的根因诊断。仅输出严格 JSON（不要多余前后缀解释）：\n{\"category\":\"依赖/编译/权限/网络/脚本/配置/环境/其他之一\",\"summary\":\"一句话根因结论（<=45字）\",\"root_cause\":\"具体根因分析与关键日志证据\",\"suggestions\":[\"具体修复建议或排查命令1\",\"具体修复建议或排查命令2\",\"...\"]}";
    let user_prompt = format!(
        "项目：{project_name}\n工作流：{pipeline_name}\n分支：{branch}\n状态：{status_s}\n失败步骤：{}\n触发参数：{params_json}\n\n关键日志（末尾截取）：\n{}",
        if failed_steps.is_empty() { "未标记".into() } else { failed_steps.join(", ") },
        if log_excerpt.trim().is_empty() { "（无日志输出）".into() } else { log_excerpt }
    );

    let (raw_reply, trace_id, model_name) = complete_for_tenant_traced(
        &s,
        &auth.tenant_id,
        system_prompt,
        &user_prompt,
        "Build AI Diagnosis",
        &auth.actor(),
        "build.diagnose",
        &run_id,
    )
    .await
    .map_err(AppError::bad)?;

    let (category, summary, root_cause, suggestions) = parse_diagnosis_json(&raw_reply);
    let now = db::now_ts();
    let sug_json = serde_json::to_string(&suggestions).unwrap_or_else(|_| "[]".into());
    sqlx::query(
        "INSERT INTO build_diagnosis (build_id, tenant_id, trace_id, model, category, summary, root_cause, suggestions_json, raw_markdown, created_by, created_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
         ON CONFLICT (build_id) DO UPDATE SET
           trace_id = EXCLUDED.trace_id,
           model = EXCLUDED.model,
           category = EXCLUDED.category,
           summary = EXCLUDED.summary,
           root_cause = EXCLUDED.root_cause,
           suggestions_json = EXCLUDED.suggestions_json,
           raw_markdown = EXCLUDED.raw_markdown,
           created_by = EXCLUDED.created_by,
           created_at = EXCLUDED.created_at",
    )
    .bind(&id)
    .bind(&auth.tenant_id)
    .bind(&trace_id)
    .bind(&model_name)
    .bind(&category)
    .bind(&summary)
    .bind(&root_cause)
    .bind(&sug_json)
    .bind(&raw_reply)
    .bind(&auth.actor())
    .bind(&now)
    .execute(&s.db)
    .await?;

    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "build.ai_diagnose",
        "build",
        &id,
        "ok",
        &format!("trace={trace_id} category={category}"),
    )
    .await;

    let saved = sqlx::query("SELECT * FROM build_diagnosis WHERE build_id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_one(&s.db)
        .await?;
    Ok(Json(json!({ "diagnosis": diagnosis_row_to_json(&saved), "cached": false })))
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
}
