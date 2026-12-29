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
    pub local_tc_cache: RwLock<HashMap<String, (Instant, Vec<crate::toolchain::Install>)>>,
}
