mod ai;
mod api;
mod infra;
mod ops;
mod pipeline;
mod remote;

pub(crate) use ai::{call_logs, mcp_server};
pub(crate) use api as routes;
pub(crate) use infra::{auth, config, crypto, db, error, state};
pub(crate) use ops::{monitor, notify, retention, scheduler};
pub(crate) use pipeline::{dag, engine, source_cache, toolchain, workflow};
pub(crate) use remote::{agent, git_auth, mcp, shell, ssh, upload};

use axum::http::{header, HeaderName, Method};
use std::{sync::Arc, time::Duration};
use tokio::sync::{broadcast, Mutex, Semaphore};
use tower_http::cors::{AllowOrigin, CorsLayer};

fn origin_host_is_loopback(origin: &str) -> bool {
    let stripped = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .unwrap_or("");
    let host_port = stripped.split('/').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

pub(crate) fn is_cors_origin_allowed(origin: &str, allowed: &[String], public_url: &str) -> bool {
    let norm = origin.trim().trim_end_matches('/');
    if norm.is_empty() {
        return false;
    }
    if allowed.iter().any(|a| a == "*" || a.eq_ignore_ascii_case(norm)) {
        return true;
    }
    if !public_url.is_empty() && norm.eq_ignore_ascii_case(public_url.trim_end_matches('/')) {
        return true;
    }
    origin_host_is_loopback(norm)
}

fn build_cors_layer(cfg: &config::Config) -> CorsLayer {
    if cfg.cors_origins.iter().any(|o| o == "*") {
        return CorsLayer::very_permissive();
    }
    let allowed = cfg.cors_origins.clone();
    let public_url = cfg.public_url.clone();
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(move |origin, _parts| {
            origin
                .to_str()
                .map(|o| is_cors_origin_allowed(o, &allowed, &public_url))
                .unwrap_or(false)
        }))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
            Method::HEAD,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
            HeaderName::from_static("mcp-session-id"),
            HeaderName::from_static("last-event-id"),
        ])
}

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
    let mcp_server = Arc::new(mcp_server::McpServerHub::new());
    let state = Arc::new(state::AppState {
        db: pool,
        key,
        cfg: cfg.clone(),
        http,
        mcp,
        log_tx,
        cancel: Mutex::new(Default::default()),
        sem: Semaphore::new(cfg.max_concurrent_builds),
        agents,
        run_sources,
        mcp_server,
        run_locks: Mutex::new(Default::default()),
        env_locks: Mutex::new(Default::default()),
        local_tc_cache: tokio::sync::RwLock::new(Default::default()),
        login_limiter: Mutex::new(Default::default()),
        stream_tickets: Mutex::new(Default::default()),
    });
    let sched_state = state.clone();
    tokio::spawn(scheduler::run_scheduler_loop(sched_state));
    engine::recover_interrupted_builds(state.clone()).await;
    let app = routes::router(state).layer(build_cors_layer(&cfg));
    let listener = tokio::net::TcpListener::bind(&cfg.addr).await?;
    tracing::info!("KunAIFlow listening on http://{} (data_dir={})", cfg.addr, cfg.data_dir.display());
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cors_allowlist_permits_loopback_and_configured_only() {
        let allowed = vec!["https://devops.example.com".to_string()];
        assert!(is_cors_origin_allowed("http://127.0.0.1:8090", &allowed, ""));
        assert!(is_cors_origin_allowed("http://localhost:5173", &allowed, ""));
        assert!(is_cors_origin_allowed("https://devops.example.com", &allowed, ""));
        assert!(is_cors_origin_allowed("https://kf.internal", &[], "https://kf.internal/"));
        assert!(!is_cors_origin_allowed("https://evil.example.com", &allowed, "https://kf.internal"));
        assert!(!is_cors_origin_allowed("http://localhost.evil.com", &allowed, ""));
    }
}
