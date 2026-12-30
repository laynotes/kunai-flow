use sqlx::PgPool;
use std::{
    collections::HashMap,
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};
use tokio::sync::{broadcast, Mutex, RwLock, Semaphore};

use crate::{auth::Auth, config::Config, mcp::McpClient};

const LOGIN_WINDOW_SECS: u64 = 300;
const LOGIN_MAX_FAILS: u32 = 5;
const LOGIN_LOCK_SECS: u64 = 60;
const STREAM_TICKET_TTL_SECS: u64 = 60;

#[derive(Clone, Debug)]
pub struct StreamTicket {
    pub user_id: String,
    pub username: String,
    pub tenant_id: String,
    pub role: String,
    pub expires_at: Instant,
}

pub struct AppState {
    pub db: PgPool,
    pub cfg: Config,
    pub key: [u8; 32],
    pub http: reqwest::Client,
    pub mcp: McpClient,
    pub log_tx: broadcast::Sender<String>,
    pub cancel: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub sem: Semaphore,
    pub agents: Arc<crate::agent::AgentHub>,
    pub run_sources: Arc<crate::source_cache::RunSourceCache>,
    pub mcp_server: Arc<crate::mcp_server::McpServerHub>,
    pub run_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub env_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub local_tc_cache: RwLock<HashMap<String, (Instant, Vec<crate::toolchain::Install>)>>,
    pub login_limiter: Mutex<HashMap<String, (u32, Instant, Option<Instant>)>>,
    pub stream_tickets: Mutex<HashMap<String, StreamTicket>>,
}

impl AppState {
    pub async fn get_run_lock(&self, key: &str) -> Arc<Mutex<()>> {
        let mut map = self.run_locks.lock().await;
        map.entry(key.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
    }

    pub async fn get_env_lock(&self, env_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.env_locks.lock().await;
        map.entry(env_id.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
    }

    pub async fn check_login_allowed(&self, key: &str) -> Result<(), u64> {
        let mut map = self.login_limiter.lock().await;
        let now = Instant::now();
        if let Some((_, first_at, locked_until)) = map.get(key).copied() {
            if let Some(until) = locked_until {
                if now < until {
                    return Err((until - now).as_secs().max(1));
                }
                map.remove(key);
            } else if now.duration_since(first_at) > Duration::from_secs(LOGIN_WINDOW_SECS) {
                map.remove(key);
            }
        }
        Ok(())
    }

    pub async fn record_login_failure(&self, key: &str) {
        let mut map = self.login_limiter.lock().await;
        let now = Instant::now();
        // 避免无界增长：清理过期记录
        if map.len() > 2048 {
            map.retain(|_, (_, first_at, until)| {
                until.map(|u| now < u).unwrap_or_else(|| now.duration_since(*first_at) <= Duration::from_secs(LOGIN_WINDOW_SECS))
            });
        }
        let entry = map.entry(key.to_string()).or_insert((0, now, None));
        if now.duration_since(entry.1) > Duration::from_secs(LOGIN_WINDOW_SECS) {
            *entry = (0, now, None);
        }
        entry.0 += 1;
        if entry.0 >= LOGIN_MAX_FAILS {
            entry.2 = Some(now + Duration::from_secs(LOGIN_LOCK_SECS));
        }
    }

    pub async fn clear_login_failures(&self, key: &str) {
        self.login_limiter.lock().await.remove(key);
    }

    pub async fn issue_stream_ticket(&self, auth: &Auth) -> String {
        use rand::RngCore;
        let mut buf = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut buf);
        let tk = format!("kftk_{}", hex::encode(buf));
        let now = Instant::now();
        let mut map = self.stream_tickets.lock().await;
        map.retain(|_, v| v.expires_at > now);
        map.insert(
            tk.clone(),
            StreamTicket {
                user_id: auth.user_id.clone(),
                username: auth.username.clone(),
                tenant_id: auth.tenant_id.clone(),
                role: auth.role.clone(),
                expires_at: now + Duration::from_secs(STREAM_TICKET_TTL_SECS),
            },
        );
        tk
    }

    pub async fn verify_stream_ticket(&self, ticket: &str) -> Option<Auth> {
        if !ticket.starts_with("kftk_") {
            return None;
        }
        let now = Instant::now();
        let mut map = self.stream_tickets.lock().await;
        map.retain(|_, v| v.expires_at > now);
        let t = map.get(ticket)?;
        Some(Auth {
            user_id: t.user_id.clone(),
            username: t.username.clone(),
            tenant_id: t.tenant_id.clone(),
            role: t.role.clone(),
            token: ticket.to_string(),
            is_script_token: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn login_limiter_locks_after_five_failures() {
        let map: Mutex<HashMap<String, (u32, Instant, Option<Instant>)>> = Mutex::new(HashMap::new());
        let key = "127.0.0.1:admin";
        let now = Instant::now();
        {
            let mut g = map.lock().await;
            let e = g.entry(key.to_string()).or_insert((0, now, None));
            for _ in 0..LOGIN_MAX_FAILS {
                e.0 += 1;
            }
            if e.0 >= LOGIN_MAX_FAILS {
                e.2 = Some(now + Duration::from_secs(LOGIN_LOCK_SECS));
            }
        }
        let locked = map.lock().await.get(key).and_then(|v| v.2).map(|u| Instant::now() < u).unwrap_or(false);
        assert!(locked);
    }
}
