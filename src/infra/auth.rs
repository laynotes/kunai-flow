use axum::{extract::FromRequestParts, http::request::Parts};
use rand::RngCore;
use sqlx::{postgres::PgPool, Row};
use std::sync::Arc;

use crate::{db, error::{ApiResult, AppError}, state::AppState};

#[derive(Clone, Debug)]
pub struct Auth {
    pub user_id: String,
    pub username: String,
    pub tenant_id: String,
    pub role: String,
    pub token: String,
    pub is_script_token: bool,
}

pub fn role_rank(role: &str) -> i32 {
    match role { "admin" => 3, "member" => 2, _ => 1 }
}

impl Auth {
    pub fn require(&self, min_role: &str) -> ApiResult<()> {
        if role_rank(&self.role) >= role_rank(min_role) { Ok(()) }
        else { Err(AppError::forbidden(format!("role {} required", min_role))) }
    }
    pub fn actor(&self) -> String { format!("user:{}", self.username) }
}

pub async fn issue_token(pool: &PgPool, user_id: &str, tenant_id: &str) -> Result<String, sqlx::Error> {
    let mut b = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut b);
    let token = hex::encode(b);
    let exp = (chrono::Utc::now() + chrono::Duration::days(7)).format("%Y-%m-%d %H:%M:%S%.3f").to_string();
    sqlx::query("DELETE FROM session WHERE expires_at < $1").bind(db::now_ts()).execute(pool).await?;
    sqlx::query("INSERT INTO session (token, user_id, tenant_id, expires_at) VALUES ($1, $2, $3, $4)")
        .bind(&token).bind(user_id).bind(tenant_id).bind(exp).execute(pool).await?;
    Ok(token)
}

pub async fn load_auth(pool: &PgPool, token: &str) -> Option<Auth> {
    if token.is_empty() { return None; }
    let row = sqlx::query("SELECT s.token, s.user_id, s.tenant_id, u.username, m.role
         FROM session s JOIN app_user u ON u.id = s.user_id
         JOIN tenant_member m ON m.user_id = s.user_id AND m.tenant_id = s.tenant_id
         WHERE s.token = $1 AND s.expires_at > $2"
    ).bind(token).bind(db::now_ts()).fetch_optional(pool).await.ok().flatten()?;
    Some(Auth {
        token: row.get("token"),
        user_id: row.get("user_id"),
        tenant_id: row.get("tenant_id"),
        username: row.get("username"),
        role: row.get("role"),
        is_script_token: false,
    })
}

impl FromRequestParts<Arc<AppState>> for Auth {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> Result<Self, Self::Rejection> {
        let header = parts.headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
        let mut token = header.strip_prefix("Bearer ").unwrap_or("").trim().to_string();
        let mut ticket = String::new();
        if token.is_empty() {
            if let Some(q) = parts.uri.query() {
                for kv in q.split('&') {
                    if let Some(v) = kv.strip_prefix("ticket=") {
                        ticket = urlencoding_decode(v);
                    } else if let Some(v) = kv.strip_prefix("token=") {
                        token = urlencoding_decode(v);
                    }
                }
            }
        }
        if !ticket.is_empty() {
            let method = parts.method.as_str();
            if method != "GET" && method != "HEAD" {
                return Err(AppError::forbidden("短时票据仅允许用于 GET/HEAD 流式或下载请求"));
            }
            return state
                .verify_stream_ticket(&ticket)
                .await
                .ok_or_else(|| AppError::unauthorized("短时票据无效或已过期"));
        }
        let mut auth = match load_auth(&state.db, &token).await {
            Some(a) => a,
            None => crate::scheduler::load_script_token(state, &token).await.ok_or_else(|| AppError::unauthorized("not logged in or invalid token"))?,
        };
        if auth.is_script_token {
            let method = parts.method.as_str();
            let path = parts.uri.path();
            if !crate::scheduler::script_token_allows(method, path) {
                return Err(AppError::forbidden("脚本触发令牌仅允许触发/查询构建与执行测试"));
            }
            auth.role = "member".into();
        }
        Ok(auth)
    }
}

fn urlencoding_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) { out.push(v); i += 3; continue; }
        }
        if bytes[i] == b'+' { out.push(b' '); } else { out.push(bytes[i]); }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
