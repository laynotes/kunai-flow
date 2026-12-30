use axum::{
    extract::State,
    Json,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use lettre::{
    message::{Mailbox, MultiPart},
    transport::smtp::{authentication::Credentials, AsyncSmtpTransport},
    Address, AsyncTransport, Message, Tokio1Executor,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::{collections::HashSet, str::FromStr, sync::Arc, time::Duration};

use crate::{auth::Auth, crypto, db, error::{ApiResult, AppError}, state::AppState};

fn event_meta(event: &str) -> (&'static str, &'static str, &'static str) {
    match event {
        "build.succeeded" => ("构建成功", "green", "✅"),
        "build.failed" => ("构建失败", "red", "❌"),
        "deployment.succeeded" => ("部署成功", "green", "🚀"),
        "deployment.failed" => ("部署失败", "red", "🚨"),
        "deployment.auto_rollback" => ("触发自动回滚", "orange", "⏪"),
        "approval.pending" => ("待人工审批", "orange", "⏳"),
        "monitor.down" => ("服务拨测告警", "red", "🔴"),
        "monitor.recovered" => ("服务拨测恢复", "green", "🟢"),
        "alert.test" => ("通知通道测试", "blue", "🔔"),
        _ => ("系统事件通知", "orange", "ℹ️"),
    }
}

fn payload_lines(payload: &Value) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let get = |k: &str| {
        payload
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    if let Some(v) = get("project_name") {
        rows.push(("项目".into(), v));
    }
    if let Some(v) = get("approval_kind") {
        rows.push(("审批类型".into(), v));
    }
    if let Some(v) = get("monitor_name") {
        rows.push(("监控项".into(), v));
    }
    if let Some(v) = get("target") {
        rows.push(("探测目标".into(), v));
    }
    if let Some(v) = get("pipeline_name") {
        let mut label = v;
        if let Some(j) = get("job_name") {
            if j != label {
                label = format!("{label} · {j}");
            }
        }
        rows.push(("工作流".into(), label));
    }
    if let Some(v) = get("env_name") {
        let env_t = get("env_type").unwrap_or_default();
        rows.push((
            "目标环境".into(),
            if env_t.is_empty() { v } else { format!("{v} ({env_t})") },
        ));
    }
    if let Some(v) = get("step_name") {
        rows.push(("审批节点".into(), v));
    }
    if let Some(v) = get("approvers") {
        rows.push(("审批人".into(), v));
    }
    if let Some(v) = get("timeout_text") {
        rows.push(("超时限制".into(), v));
    }
    if let Some(v) = get("branch") {
        rows.push(("分支".into(), v));
    }
    if let Some(v) = get("trigger_by").or_else(|| get("deployed_by")) {
        rows.push(("触发人".into(), v));
    }
    if let Some(v) = get("run_id") {
        rows.push(("运行 ID".into(), v.chars().take(12).collect()));
    }
    if let Some(v) = get("build_id") {
        rows.push(("构建 ID".into(), v.chars().take(12).collect()));
    }
    if let Some(v) = get("deployment_id") {
        rows.push(("部署 ID".into(), v.chars().take(12).collect()));
    }
    if let Some(v) = get("rollback_to_build") {
        rows.push(("回滚至构建".into(), v.chars().take(12).collect()));
    }
    if let Some(v) = get("rollback_deployment_id") {
        rows.push(("回滚部署 ID".into(), v.chars().take(12).collect()));
    }
    if let Some(v) = get("strategy") {
        rows.push(("策略".into(), v));
    }
    if let Some(code) = payload.get("status_code").and_then(Value::as_i64).filter(|&c| c > 0) {
        rows.push(("状态码".into(), code.to_string()));
    }
    if let Some(ms) = payload.get("latency_ms").and_then(|v| {
        v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
    }) {
        rows.push(("耗时".into(), format!("{ms} ms")));
    }
    if let Some(n) = payload.get("consecutive_fails").and_then(Value::as_i64).filter(|&n| n > 0) {
        rows.push(("连续失败".into(), format!("{n} 次")));
    }
    if let Some(v) = get("error") {
        let clipped: String = v.chars().take(280).collect();
        rows.push(("错误信息".into(), clipped));
    }
    if let Some(v) = get("message") {
        rows.push(("消息".into(), v));
    }
    rows
}

fn format_markdown_fields(rows: &[(String, String)], ts: &str) -> String {
    let mut lines: Vec<String> = rows
        .iter()
        .map(|(k, v)| format!("- **{k}**：{v}"))
        .collect();
    lines.push(format!("- **时间**：{ts}"));
    lines.join("\n")
}

pub fn feishu_sign(secret: &str, timestamp_secs: &str) -> String {
    let key = format!("{timestamp_secs}\n{secret}");
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key.as_bytes()).expect("hmac key");
    mac.update(b"");
    B64.encode(mac.finalize().into_bytes())
}

pub fn dingtalk_sign_url(base_url: &str, secret: &str, ts_ms: i64) -> String {
    if secret.trim().is_empty() {
        return base_url.to_string();
    }
    let string_to_sign = format!("{ts_ms}\n{secret}");
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(string_to_sign.as_bytes());
    let sig_b64 = B64.encode(mac.finalize().into_bytes());
    let encoded = percent_encode_component(&sig_b64);
    let sep = if base_url.contains('?') { '&' } else { '?' };
    format!("{base_url}{sep}timestamp={ts_ms}&sign={encoded}")
}

fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn build_feishu_card(event: &str, payload: &Value, secret: &str, ts_str: &str, ts_secs: i64) -> Value {
    let (title, color, emoji) = event_meta(event);
    let rows = payload_lines(payload);
    let md = format_markdown_fields(&rows, ts_str);
    let mut body = json!({
        "msg_type": "interactive",
        "card": {
            "config": { "wide_screen_mode": true },
            "header": {
                "title": {
                    "tag": "plain_text",
                    "content": format!("{emoji} KunAIFlow · {title}")
                },
                "template": color
            },
            "elements": [
                {
                    "tag": "div",
                    "text": {
                        "tag": "lark_md",
                        "content": md
                    }
                },
                {
                    "tag": "note",
                    "elements": [
                        { "tag": "plain_text", "content": format!("事件：{event} · 来自 KunAIFlow（鲲流）") }
                    ]
                }
            ]
        }
    });
    if !secret.trim().is_empty() {
        let ts_s = ts_secs.to_string();
        let sign = feishu_sign(secret, &ts_s);
        body["timestamp"] = Value::String(ts_s);
        body["sign"] = Value::String(sign);
    }
    body
}

pub fn build_dingtalk_markdown(event: &str, payload: &Value, ts_str: &str) -> Value {
    let (title, _, emoji) = event_meta(event);
    let rows = payload_lines(payload);
    let md = format!(
        "### {emoji} KunAIFlow · {title}\n\n{}\n\n> 事件：`{event}`",
        format_markdown_fields(&rows, ts_str)
    );
    json!({
        "msgtype": "markdown",
        "markdown": {
            "title": format!("KunAIFlow · {title}"),
            "text": md
        }
    })
}

pub fn build_wecom_markdown(event: &str, payload: &Value, ts_str: &str) -> Value {
    let (title, color, emoji) = event_meta(event);
    let wecom_color = match color {
        "green" => "info",
        "red" => "warning",
        _ => "comment",
    };
    let rows = payload_lines(payload);
    let md = format!(
        "### {emoji} <font color=\"{wecom_color}\">KunAIFlow · {title}</font>\n{}\n> 事件：`{event}`",
        format_markdown_fields(&rows, ts_str)
    );
    json!({
        "msgtype": "markdown",
        "markdown": {
            "content": md
        }
    })
}

pub fn check_bot_response(channel: &str, status_ok: bool, http_status: u16, body_text: &str) -> Result<String, String> {
    if !status_ok {
        return Err(format!("HTTP {http_status}: {}", body_text.chars().take(160).collect::<String>()));
    }
    if let Ok(v) = serde_json::from_str::<Value>(body_text) {
        match channel {
            "feishu" => {
                let code = v.get("code").or_else(|| v.get("StatusCode")).and_then(Value::as_i64);
                if let Some(c) = code {
                    if c != 0 {
                        let msg = v.get("msg").or_else(|| v.get("StatusMessage")).and_then(Value::as_str).unwrap_or("飞书返回错误");
                        return Err(format!("飞书错误 ({c}): {msg}"));
                    }
                }
            }
            "dingtalk" | "wecom" => {
                if let Some(errcode) = v.get("errcode").and_then(Value::as_i64) {
                    if errcode != 0 {
                        let errmsg = v.get("errmsg").and_then(Value::as_str).unwrap_or("机器人返回错误");
                        return Err(format!("通道错误 ({errcode}): {errmsg}"));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(format!("HTTP {http_status}"))
}

pub async fn send_notification(
    http: &reqwest::Client,
    channel: &str,
    target: &str,
    secret: &str,
    tenant_id: &str,
    event: &str,
    payload: &Value,
) -> (String, String) {
    let target = target.trim();
    if !target.starts_with("http://") && !target.starts_with("https://") {
        return ("failed".to_string(), "机器人 Webhook 地址必须以 http(s):// 开头".to_string());
    }
    let now_utc = chrono::Utc::now();
    let ts_str = db::now_ts();
    let ts_secs = now_utc.timestamp();
    let ts_ms = now_utc.timestamp_millis();

    let (url, body, sig_hdr) = match channel {
        "feishu" => (
            target.to_string(),
            build_feishu_card(event, payload, secret, &ts_str, ts_secs),
            None,
        ),
        "dingtalk" => (
            dingtalk_sign_url(target, secret, ts_ms),
            build_dingtalk_markdown(event, payload, &ts_str),
            None,
        ),
        "wecom" => (
            target.to_string(),
            build_wecom_markdown(event, payload, &ts_str),
            None,
        ),
        "webhook" => {
            let b = json!({ "event": event, "tenant_id": tenant_id, "ts": ts_str, "data": payload });
            let hdr = if !secret.trim().is_empty() {
                let raw = serde_json::to_vec(&b).unwrap_or_default();
                Some(format!("sha256={}", crypto::hmac_sha256_hex(secret.as_bytes(), &raw)))
            } else {
                None
            };
            (target.to_string(), b, hdr)
        }
        other => {
            return ("skipped".to_string(), format!("暂不支持的通知通道：{other}"));
        }
    };

    let mut req = http.post(&url).json(&body).timeout(Duration::from_secs(10));
    if let Some(sig) = sig_hdr {
        req = req.header("X-KunAIFlow-Signature", sig);
    }

    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            let ok = status.is_success();
            let text = resp.text().await.unwrap_or_default();
            match check_bot_response(channel, ok, status.as_u16(), &text) {
                Ok(detail) => ("sent".to_string(), detail),
                Err(err) => ("failed".to_string(), err),
            }
        }
        Err(e) => ("failed".to_string(), format!("发送失败: {e}")),
    }
}

// ───────────────────────── 邮件（SMTP）通知 ─────────────────────────

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub password: String,
    pub from_addr: String,
    pub from_name: String,
}

pub fn parse_recipients(raw: &str) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for part in raw.split(|c: char| matches!(c, ',' | ';' | '，' | '；') || c.is_whitespace()) {
        let addr = part.trim();
        if addr.is_empty() {
            continue;
        }
        Address::from_str(addr).map_err(|_| format!("收件人邮箱格式无效：{addr}"))?;
        let key = addr.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(addr.to_string());
        }
    }
    if out.is_empty() {
        return Err("请至少填写一个有效的收件人邮箱".into());
    }
    Ok(out)
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn build_email_content(event: &str, payload: &Value, ts_str: &str) -> (String, String, String) {
    let (title, color, emoji) = event_meta(event);
    let accent = match color {
        "green" => "#16a34a",
        "red" => "#dc2626",
        "blue" => "#2563eb",
        _ => "#d97706",
    };
    let context_tag = payload
        .get("project_name")
        .or_else(|| payload.get("monitor_name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let subject = match context_tag {
        Some(ctx) => format!("[KunAIFlow] {emoji} {title} · {ctx}"),
        None => format!("[KunAIFlow] {emoji} {title}"),
    };
    let mut rows = payload_lines(payload);
    rows.push(("时间".into(), ts_str.to_string()));

    let mut plain_lines = vec![format!("KunAIFlow · {title}"), String::new()];
    let mut tr_html = String::new();
    for (k, v) in &rows {
        plain_lines.push(format!("{k}：{v}"));
        tr_html.push_str(&format!(
            "<tr><td style=\"padding:8px 12px;color:#64748b;font-size:13px;white-space:nowrap;border-bottom:1px solid #e2e8f0;vertical-align:top;width:110px;\">{}</td><td style=\"padding:8px 12px;color:#0f172a;font-size:13px;border-bottom:1px solid #e2e8f0;word-break:break-word;\">{}</td></tr>",
            html_escape(k),
            html_escape(v),
        ));
    }
    plain_lines.push(String::new());
    plain_lines.push(format!("事件：{event} · 来自 KunAIFlow（鲲流）"));
    let plain = plain_lines.join("\n");

    let html = format!(
        "<!doctype html><html><body style=\"margin:0;padding:24px;background:#f1f5f9;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;\">\
<div style=\"max-width:600px;margin:0 auto;background:#ffffff;border-radius:10px;overflow:hidden;border:1px solid #e2e8f0;\">\
<div style=\"background:{accent};color:#ffffff;padding:16px 20px;font-size:16px;font-weight:600;\">{emoji} KunAIFlow · {title_esc}</div>\
<div style=\"padding:8px 8px 4px;\"><table style=\"width:100%;border-collapse:collapse;\">{tr_html}</table></div>\
<div style=\"padding:12px 20px;background:#f8fafc;color:#64748b;font-size:12px;\">事件：<code>{event_esc}</code> · 来自 KunAIFlow（鲲流）</div>\
</div></body></html>",
        title_esc = html_escape(title),
        event_esc = html_escape(event),
    );
    (subject, plain, html)
}

pub async fn load_smtp_config(s: &Arc<AppState>, tenant_id: &str) -> Option<SmtpConfig> {
    let row = sqlx::query("SELECT * FROM smtp_config WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await
        .ok()
        .flatten()?;
    let pw_ct = db::col_str(&row, "password_ciphertext");
    let password = if !pw_ct.is_empty() {
        crypto::open(&s.key, &pw_ct).unwrap_or_default()
    } else {
        String::new()
    };
    Some(SmtpConfig {
        enabled: db::col_i64(&row, "enabled") != 0,
        host: db::col_str(&row, "host"),
        port: db::col_i64(&row, "port").clamp(1, 65535) as u16,
        security: {
            let sec = db::col_str(&row, "security");
            if matches!(sec.as_str(), "tls" | "starttls" | "none") { sec } else { "starttls".into() }
        },
        username: db::col_str(&row, "username"),
        password,
        from_addr: db::col_str(&row, "from_addr"),
        from_name: {
            let n = db::col_str(&row, "from_name");
            if n.trim().is_empty() { "KunAIFlow".into() } else { n }
        },
    })
}

pub async fn send_email_notification(
    cfg: &SmtpConfig,
    recipients_raw: &str,
    event: &str,
    payload: &Value,
    require_enabled: bool,
) -> (String, String) {
    if require_enabled && !cfg.enabled {
        return ("skipped".into(), "邮件 SMTP 通知未启用".into());
    }
    if cfg.host.trim().is_empty() {
        return ("failed".into(), "SMTP 主机未配置".into());
    }
    let from_address = match Address::from_str(cfg.from_addr.trim()) {
        Ok(a) => a,
        Err(_) => return ("failed".into(), "发件人邮箱地址无效".into()),
    };
    let recipients = match parse_recipients(recipients_raw) {
        Ok(r) => r,
        Err(e) => return ("failed".into(), e),
    };

    let from_name = {
        let n = cfg.from_name.trim();
        if n.is_empty() { None } else { Some(n.to_string()) }
    };
    let ts_str = db::now_ts();
    let (subject, plain, html) = build_email_content(event, payload, &ts_str);

    let mut builder = Message::builder()
        .from(Mailbox::new(from_name, from_address))
        .subject(subject);
    for r in &recipients {
        if let Ok(addr) = Address::from_str(r) {
            builder = builder.to(Mailbox::new(None, addr));
        }
    }
    let message = match builder.multipart(MultiPart::alternative_plain_html(plain, html)) {
        Ok(m) => m,
        Err(e) => return ("failed".into(), format!("构造邮件失败: {e}")),
    };

    let transport_builder = match cfg.security.as_str() {
        "tls" => match AsyncSmtpTransport::<Tokio1Executor>::relay(cfg.host.trim()) {
            Ok(b) => b.port(cfg.port),
            Err(e) => return ("failed".into(), format!("SMTP TLS 初始化失败: {e}")),
        },
        "none" => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(cfg.host.trim()).port(cfg.port),
        _ => match AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(cfg.host.trim()) {
            Ok(b) => b.port(cfg.port),
            Err(e) => return ("failed".into(), format!("SMTP STARTTLS 初始化失败: {e}")),
        },
    };
    let mut transport_builder = transport_builder.timeout(Some(Duration::from_secs(12)));
    if !cfg.username.trim().is_empty() || !cfg.password.is_empty() {
        transport_builder = transport_builder.credentials(Credentials::new(
            cfg.username.trim().to_string(),
            cfg.password.clone(),
        ));
    }
    let mailer = transport_builder.build();
    match mailer.send(message).await {
        Ok(_) => ("sent".into(), format!("已发送至 {} 个收件人", recipients.len())),
        Err(e) => ("failed".into(), format!("SMTP 发送失败: {e}")),
    }
}

pub async fn get_smtp_config(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let row = sqlx::query("SELECT enabled, host, port, security, username, password_ciphertext, from_addr, from_name, updated_at FROM smtp_config WHERE tenant_id = $1")
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?;
    let Some(r) = row else {
        return Ok(Json(json!({
            "enabled": false,
            "host": "",
            "port": 587,
            "security": "starttls",
            "username": "",
            "has_password": false,
            "from_addr": "",
            "from_name": "KunAIFlow",
            "updated_at": ""
        })));
    };
    Ok(Json(json!({
        "enabled": db::col_i64(&r, "enabled") != 0,
        "host": db::col_str(&r, "host"),
        "port": db::col_i64(&r, "port").clamp(1, 65535),
        "security": db::col_str(&r, "security"),
        "username": db::col_str(&r, "username"),
        "has_password": !db::col_str(&r, "password_ciphertext").is_empty(),
        "from_addr": db::col_str(&r, "from_addr"),
        "from_name": db::col_str(&r, "from_name"),
        "updated_at": db::col_str(&r, "updated_at"),
    })))
}

#[derive(Deserialize)]
pub struct SmtpConfigReq {
    pub enabled: Option<bool>,
    pub host: String,
    pub port: Option<i64>,
    pub security: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub clear_password: Option<bool>,
    pub from_addr: String,
    pub from_name: Option<String>,
}

pub async fn update_smtp_config(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<SmtpConfigReq>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let enabled = req.enabled.unwrap_or(false);
    let host = req.host.trim().to_string();
    let security = req.security.as_deref().unwrap_or("starttls").trim().to_ascii_lowercase();
    if !matches!(security.as_str(), "starttls" | "tls" | "none") {
        return Err(AppError::bad("安全连接类型仅支持 starttls / tls / none"));
    }
    let port = req.port.unwrap_or(match security.as_str() {
        "tls" => 465,
        "none" => 25,
        _ => 587,
    });
    if !(1..=65535).contains(&port) {
        return Err(AppError::bad("SMTP 端口需在 1 ~ 65535 之间"));
    }
    let from_addr = req.from_addr.trim().to_string();
    if enabled && host.is_empty() {
        return Err(AppError::bad("启用邮件通知时 SMTP 主机不能为空"));
    }
    if enabled && from_addr.is_empty() {
        return Err(AppError::bad("启用邮件通知时发件人邮箱不能为空"));
    }
    if !from_addr.is_empty() {
        Address::from_str(&from_addr).map_err(|_| AppError::bad("发件人邮箱格式无效"))?;
    }
    let username = req.username.as_deref().unwrap_or("").trim().to_string();
    let from_name = req.from_name.as_deref().map(str::trim).filter(|v| !v.is_empty()).unwrap_or("KunAIFlow").to_string();

    let existing_ct = sqlx::query("SELECT password_ciphertext FROM smtp_config WHERE tenant_id = $1")
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?
        .map(|r| db::col_str(&r, "password_ciphertext"))
        .unwrap_or_default();
    let password_ct = if req.clear_password.unwrap_or(false) {
        String::new()
    } else if let Some(pw) = req.password.as_deref().filter(|v| !v.is_empty()) {
        crypto::seal(&s.key, pw).map_err(AppError::internal)?
    } else {
        existing_ct
    };
    let now = db::now_ts();
    sqlx::query(
        "INSERT INTO smtp_config (tenant_id, enabled, host, port, security, username, password_ciphertext, from_addr, from_name, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         ON CONFLICT (tenant_id) DO UPDATE SET \
         enabled = EXCLUDED.enabled, host = EXCLUDED.host, port = EXCLUDED.port, security = EXCLUDED.security, \
         username = EXCLUDED.username, password_ciphertext = EXCLUDED.password_ciphertext, \
         from_addr = EXCLUDED.from_addr, from_name = EXCLUDED.from_name, updated_at = EXCLUDED.updated_at"
    )
        .bind(&auth.tenant_id)
        .bind(if enabled { 1 } else { 0 })
        .bind(&host)
        .bind(port)
        .bind(&security)
        .bind(&username)
        .bind(&password_ct)
        .bind(&from_addr)
        .bind(&from_name)
        .bind(&now)
        .execute(&s.db)
        .await?;
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "smtp.config.update",
        "smtp_config",
        &auth.tenant_id,
        "ok",
        &format!("host={host}:{port} security={security} enabled={enabled}"),
    ).await;
    Ok(Json(json!({ "ok": true, "has_password": !password_ct.is_empty(), "updated_at": now })))
}

#[derive(Deserialize)]
pub struct SmtpTestReq {
    pub to: String,
}

pub async fn test_smtp_config(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<SmtpTestReq>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let cfg = load_smtp_config(&s, &auth.tenant_id)
        .await
        .ok_or_else(|| AppError::bad("尚未保存 SMTP 配置，请先填写并保存"))?;
    let payload = json!({
        "project_name": "KunAIFlow",
        "pipeline_name": "邮件 SMTP 连通性测试",
        "trigger_by": auth.username,
        "message": "这是一封来自 KunAIFlow（鲲流）的 SMTP 测试邮件"
    });
    let (status, detail) = send_email_notification(&cfg, &req.to, "alert.test", &payload, false).await;
    sqlx::query("INSERT INTO alert_delivery (id, tenant_id, rule_id, event, channel, status, detail, ts) VALUES ($1, $2, NULL, 'alert.test', 'email', $3, $4, $5)")
        .bind(db::new_id()).bind(&auth.tenant_id).bind(&status).bind(&detail).bind(db::now_ts())
        .execute(&s.db).await.ok();
    if status == "sent" {
        Ok(Json(json!({ "ok": true, "detail": detail })))
    } else {
        Err(AppError::bad(detail))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feishu_card_and_signature_work() {
        let payload = json!({ "project_name": "svc-tde", "pipeline_name": "加密打包", "branch": "main", "error": "mvn failed" });
        let card = build_feishu_card("build.failed", &payload, "sec123", "2026-12-30 11:00:00", 1798628400);
        assert_eq!(card["msg_type"], "interactive");
        assert_eq!(card["card"]["header"]["template"], "red");
        assert_eq!(card["timestamp"], "1798628400");
        assert!(!card["sign"].as_str().unwrap_or("").is_empty());
        assert!(card["card"]["elements"][0]["text"]["content"].as_str().unwrap().contains("svc-tde"));
    }

    #[test]
    fn dingtalk_and_wecom_format_and_sign() {
        let url = dingtalk_sign_url("https://oapi.dingtalk.com/robot/send?access_token=abc", "SECtest", 1700000000000);
        assert!(url.contains("&timestamp=1700000000000&sign="));
        assert!(!url.split("sign=").nth(1).unwrap().contains('+'));

        let dt = build_dingtalk_markdown("deployment.succeeded", &json!({ "env_name": "prod" }), "2026-12-30");
        assert_eq!(dt["msgtype"], "markdown");
        assert!(dt["markdown"]["text"].as_str().unwrap().contains("部署成功"));

        let wc = build_wecom_markdown("build.failed", &json!({ "branch": "dev" }), "2026-12-30");
        assert_eq!(wc["msgtype"], "markdown");
        assert!(wc["markdown"]["content"].as_str().unwrap().contains("warning"));
    }

    #[test]
    fn bot_response_checks_business_errcode() {
        assert!(check_bot_response("feishu", true, 200, r#"{"code":0,"msg":"success"}"#).is_ok());
        assert!(check_bot_response("feishu", true, 200, r#"{"code":19021,"msg":"sign match fail"}"#).is_err());
        assert!(check_bot_response("dingtalk", true, 200, r#"{"errcode":310000,"errmsg":"sign not match"}"#).is_err());
        assert!(check_bot_response("wecom", true, 200, r#"{"errcode":0,"errmsg":"ok"}"#).is_ok());
    }

    #[test]
    fn parse_recipients_validates_and_deduplicates() {
        let list = parse_recipients("ops@example.com， dev@example.com; OPS@example.com\nqa@example.com").unwrap();
        assert_eq!(list, vec!["ops@example.com", "dev@example.com", "qa@example.com"]);
        assert!(parse_recipients("   , ; ").is_err());
        assert!(parse_recipients("ok@example.com, not-an-email").is_err());
    }

    #[test]
    fn build_email_content_escapes_html_and_supports_new_events() {
        let (subj, plain, html) = build_email_content(
            "monitor.down",
            &json!({
                "monitor_name": "核心网关 <prod>",
                "target": "https://api.example.com/health?a=1&b=2",
                "status_code": 502,
                "latency_ms": 1240,
                "consecutive_fails": 3,
                "error": "<script>alert(1)</script>"
            }),
            "2026-12-30 12:00:00",
        );
        assert!(subj.contains("服务拨测告警"));
        assert!(subj.contains("核心网关 <prod>"));
        assert!(plain.contains("连续失败：3 次"));
        assert!(plain.contains("耗时：1240 ms"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("a=1&amp;b=2"));

        let (rb_subj, rb_plain, rb_html) = build_email_content(
            "deployment.auto_rollback",
            &json!({
                "project_name": "orders",
                "env_name": "prod",
                "rollback_to_build": "abcdef1234567890",
                "rollback_deployment_id": "1122334455667788"
            }),
            "2026-12-30 12:01:00",
        );
        assert!(rb_subj.contains("触发自动回滚"));
        assert!(rb_plain.contains("回滚至构建：abcdef123456"));
        assert!(rb_html.contains("#d97706"));
    }

    #[test]
    fn approval_pending_notification_formats_correctly() {
        let payload = json!({
            "approval_kind": "工作流节点审批",
            "project_name": "svc-tde",
            "pipeline_name": "生产发布",
            "step_name": "发布前审批确认",
            "approvers": "admin",
            "timeout_text": "24 小时",
            "branch": "main",
            "trigger_by": "user:dev",
            "run_id": "01a2c5b20000111122223333",
            "build_id": "01b3d6c30000111122223333",
        });
        let card = build_feishu_card("approval.pending", &payload, "", "2026-12-30 15:00:00", 1798642800);
        assert_eq!(card["card"]["header"]["template"], "orange");
        let content = card["card"]["elements"][0]["text"]["content"].as_str().unwrap();
        assert!(content.contains("工作流节点审批"));
        assert!(content.contains("发布前审批确认"));
        assert!(content.contains("01a2c5b20000"));
        assert!(content.contains("24 小时"));

        let dt = build_dingtalk_markdown("approval.pending", &payload, "2026-12-30 15:00:00");
        assert!(dt["markdown"]["text"].as_str().unwrap().contains("待人工审批"));

        let (subj, plain, _html) = build_email_content("approval.pending", &payload, "2026-12-30 15:00:00");
        assert!(subj.contains("待人工审批"));
        assert!(plain.contains("审批人：admin"));
    }
}
