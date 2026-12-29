use sqlx::PgPool;
use std::{collections::HashMap, sync::{atomic::AtomicBool, Arc}};
use tokio::sync::{broadcast, Mutex, Semaphore};

use crate::{config::Config, mcp::McpClient};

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
}

impl AppState {
    pub fn is_cancelled(&self, build_id: &str) -> bool {
        self.cancel.try_lock().ok()
            .and_then(|m| m.get(build_id).map(|f| f.load(std::sync::atomic::Ordering::Relaxed)))
            .unwrap_or(false)
    }
}
