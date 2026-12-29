mod agent;
mod auth;
mod config;
mod crypto;
mod dag;
mod db;
mod engine;
mod error;
mod git_auth;
mod mcp;
mod routes;
mod scheduler;
mod shell;
mod source_cache;
mod workflow;
mod ssh;
mod state;
mod toolchain;
mod upload;

use std::{sync::{Arc}, time::Duration};
use tokio::sync::{broadcast, Mutex, Semaphore};
use tower_http::cors::CorsLayer;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let cfg = config::Config::from_env();
    let key = crypto::load_or_create_key(&cfg.data_dir);
    let pool = db::init_pool(&cfg.db_url).await?;
    db::seed_admin(&pool).await?;
    // 服务重启后把遗留 online 探针重置为 offline，等探针自动重连上报
    let _ = sqlx::query("UPDATE agent SET status = 'offline' WHERE status = 'online'").execute(&pool).await;
    let (log_tx, _) = broadcast::channel(4096);
    let mcp = mcp::McpClient::new(cfg.mcp_bin.clone(), cfg.mcp_args.clone());
    let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).build()?;
    let agents = Arc::new(agent::AgentHub::new());
    let run_sources = Arc::new(source_cache::RunSourceCache::new());
    let state = Arc::new(state::AppState {
        db: pool, key, cfg: cfg.clone(), http, mcp, log_tx,
        cancel: Mutex::new(Default::default()), sem: Semaphore::new(cfg.max_concurrent_builds),
        agents,
        run_sources,
        local_tc_cache: tokio::sync::RwLock::new(Default::default()),
    });
    let sched_state = state.clone();
    tokio::spawn(scheduler::run_scheduler_loop(sched_state));
    engine::recover_interrupted_builds(state.clone()).await;
    let app = routes::router(state).layer(CorsLayer::very_permissive());
    let listener = tokio::net::TcpListener::bind(&cfg.addr).await?;
    tracing::info!("KunAIFlow listening on http://{} (data_dir={})", cfg.addr, cfg.data_dir.display());
    axum::serve(listener, app).await?;
    Ok(())
}
