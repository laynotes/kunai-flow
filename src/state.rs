use sqlx::PgPool;
use std::{collections::HashMap, sync::{atomic::AtomicBool, Arc}, time::Instant};
use tokio::sync::{broadcast, Mutex, RwLock, Semaphore};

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
    pub run_sources: Arc<crate::source_cache::RunSourceCache>,
    pub mcp_server: Arc<crate::mcp_server::McpServerHub>,
    pub run_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub env_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub local_tc_cache: RwLock<HashMap<String, (Instant, Vec<crate::toolchain::Install>)>>,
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
}
