use futures_util::{SinkExt, StreamExt};
use kunai_agent_proto::{
    AgentToServer, CustomPathProbeSpec, CustomToolProbeSpec, DispatchTask, ServerToAgent,
    TaskKind, TaskResultPayload,
};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{atomic::{AtomicI64, Ordering}, Arc},
    time::Duration,
};
use tokio::sync::{mpsc, watch, Mutex, Semaphore};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, http::HeaderValue, Message},
};

use crate::{config::AgentConfig, exec, git_file, plugin, probe};

fn ws_url(server_url: &str) -> String {
    let base = server_url.trim_end_matches('/');
    if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}/api/agent/ws")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}/api/agent/ws")
    } else {
        format!("ws://{base}/api/agent/ws")
    }
}

fn now_ts() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

fn spawn_heartbeat_task(
    heartbeat_secs: u64,
    work_dir: PathBuf,
    tx: mpsc::UnboundedSender<AgentToServer>,
    cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    immediate_first: bool,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if immediate_first {
            tokio::time::sleep(Duration::from_secs(1)).await;
        } else {
            tokio::time::sleep(Duration::from_secs(heartbeat_secs)).await;
        }
        loop {
            let running: Vec<String> = cancels.lock().await.keys().cloned().collect();
            let wd = work_dir.clone();
            let metrics = tokio::task::spawn_blocking(move || crate::metrics::collect_host_metrics(&wd))
                .await
                .ok();
            if tx.send(AgentToServer::Heartbeat { running_tasks: running, metrics }).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(heartbeat_secs)).await;
        }
    })
}

pub async fn run_loop(cfg: AgentConfig, token: String) -> Result<(), String> {
    let mut backoff_secs = 1u64;
    loop {
        match run_once(&cfg, &token).await {
            Ok(StopReason::Shutdown(reason)) => {
                if reason.contains("禁用") || reason.contains("删除") || reason.contains("disabled") {
                    eprintln!("[agent] 收到停止指令: {reason}");
                    return Ok(());
                }
                eprintln!("[agent] 连接关闭（{reason}），{backoff_secs}s 后重连…");
            }
            Ok(StopReason::CtrlC) => {
                eprintln!("[agent] 收到退出信号，正在停止");
                return Ok(());
            }
            Err(e) => {
                eprintln!("[agent] 连接异常: {e}，{backoff_secs}s 后重连…");
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
        backoff_secs = (backoff_secs * 2).min(30);
    }
}

enum StopReason {
    Shutdown(String),
    CtrlC,
}

async fn run_once(cfg: &AgentConfig, token: &str) -> Result<StopReason, String> {
    let url = ws_url(&cfg.server_url);
    let mut req = url.as_str().into_client_request().map_err(|e| format!("构造 WS 请求失败: {e}"))?;
    let auth_val = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|e| e.to_string())?;
    req.headers_mut().insert("Authorization", auth_val);

    let (ws_stream, _) = connect_async(req).await.map_err(|e| format!("WS 连接失败 ({url}): {e}"))?;
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    let plugins = Arc::new(Mutex::new(plugin::scan_plugins(&cfg.plugins_dir, cfg.verify_plugin_sha256)));
    let mut custom_types: Vec<CustomToolProbeSpec> = Vec::new();
    let mut custom_paths: Vec<CustomPathProbeSpec> = Vec::new();
    let initial_caps = {
        let pl = plugins.lock().await;
        probe::probe_capabilities(cfg, &pl, &custom_types, &custom_paths).await
    };
    let hello = serde_json::to_string(&AgentToServer::Hello { capabilities: initial_caps }).map_err(|e| e.to_string())?;
    ws_tx.send(Message::Text(hello.into())).await.map_err(|e| format!("发送 Hello 失败: {e}"))?;

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<AgentToServer>();
    let cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>> = Arc::new(Mutex::new(HashMap::new()));
    let sem = Arc::new(Semaphore::new(cfg.max_concurrency.max(1)));
    let cfg_arc = Arc::new(cfg.clone());

    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let Ok(text) = serde_json::to_string(&msg) else { continue };
            if ws_tx.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    let mut heartbeat_secs = 15u64;
    let mut hb_task = spawn_heartbeat_task(
        heartbeat_secs,
        cfg_arc.work_dir.clone(),
        out_tx.clone(),
        cancels.clone(),
        false,
    );

    let mut stop_reason = StopReason::Shutdown("connection closed".into());
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                stop_reason = StopReason::CtrlC;
                break;
            }
            frame = ws_rx.next() => {
                let msg = match frame {
                    Some(Ok(Message::Text(t))) => match serde_json::from_str::<ServerToAgent>(&t) {
                        Ok(m) => m,
                        Err(e) => { eprintln!("[agent] 忽略无效消息: {e}"); continue; }
                    },
                    Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(e)) => {
                        stop_reason = StopReason::Shutdown(format!("read error: {e}"));
                        break;
                    }
                    _ => continue,
                };
                match msg {
                    ServerToAgent::Welcome {
                        agent_id,
                        agent_name,
                        heartbeat_secs: hb,
                        custom_types: ct,
                        custom_paths: cp,
                    } => {
                        eprintln!("[agent] 已上线: {agent_name} ({agent_id}) mode={} plugins={}",
                            cfg_arc.security_mode.as_str(),
                            plugins.lock().await.len());
                        heartbeat_secs = hb.max(5);
                        hb_task.abort();
                        hb_task = spawn_heartbeat_task(
                            heartbeat_secs,
                            cfg_arc.work_dir.clone(),
                            out_tx.clone(),
                            cancels.clone(),
                            true,
                        );
                        if !ct.is_empty() || !cp.is_empty() {
                            custom_types = ct;
                            custom_paths = cp;
                            let pl = plugins.lock().await.clone();
                            let caps = probe::probe_capabilities(&cfg_arc, &pl, &custom_types, &custom_paths).await;
                            let _ = out_tx.send(AgentToServer::ProbeReport { capabilities: caps });
                        }
                    }
                    ServerToAgent::Dispatch(task) => {
                        let (ct_tx, ct_rx) = watch::channel(false);
                        cancels.lock().await.insert(task.task_id.clone(), ct_tx);
                        let cfg_c = cfg_arc.clone();
                        let pl_c = plugins.clone();
                        let out_c = out_tx.clone();
                        let cancels_c = cancels.clone();
                        let sem_c = sem.clone();
                        tokio::spawn(async move {
                            let _permit = sem_c.acquire().await;
                            let res = execute_task(&cfg_c, &pl_c, task.clone(), ct_rx, &out_c).await;
                            cancels_c.lock().await.remove(&task.task_id);
                            let _ = out_c.send(AgentToServer::TaskResult(res));
                        });
                    }
                    ServerToAgent::CancelTask { task_id } => {
                        if let Some(tx) = cancels.lock().await.get(&task_id) {
                            let _ = tx.send(true);
                        }
                    }
                    ServerToAgent::RequestProbe { custom_types: ct, custom_paths: cp } => {
                        custom_types = ct;
                        custom_paths = cp;
                        let scanned = plugin::scan_plugins(&cfg_arc.plugins_dir, cfg_arc.verify_plugin_sha256);
                        *plugins.lock().await = scanned.clone();
                        let caps = probe::probe_capabilities(&cfg_arc, &scanned, &custom_types, &custom_paths).await;
                        let _ = out_tx.send(AgentToServer::ProbeReport { capabilities: caps });
                    }
                    ServerToAgent::Shutdown { reason } => {
                        stop_reason = StopReason::Shutdown(reason);
                        break;
                    }
                }
            }
        }
    }

    hb_task.abort();
    // 断线时取消本连接下的所有在跑任务
    for (_, tx) in cancels.lock().await.drain() {
        let _ = tx.send(true);
    }
    writer.abort();
    Ok(stop_reason)
}

async fn execute_task(
    cfg: &AgentConfig,
    plugins: &Arc<Mutex<Vec<plugin::LoadedPlugin>>>,
    task: DispatchTask,
    mut cancel_rx: watch::Receiver<bool>,
    out_tx: &mpsc::UnboundedSender<AgentToServer>,
) -> TaskResultPayload {
    let safe_key: String = task.workdir_key.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    let workdir: PathBuf = cfg.work_dir.join(if safe_key.is_empty() { &task.build_id } else { &safe_key });
    if !matches!(task.payload, TaskKind::Cleanup) {
        let _ = std::fs::create_dir_all(&workdir);
    }

    let (log_tx, mut log_rx) = mpsc::unbounded_channel::<(String, String)>();
    let seq = Arc::new(AtomicI64::new(0));
    let out_log = out_tx.clone();
    let tid_log = task.task_id.clone();
    let fwd = tokio::spawn(async move {
        while let Some((stream, line)) = log_rx.recv().await {
            let s = seq.fetch_add(1, Ordering::Relaxed) + 1;
            if out_log.send(AgentToServer::LogChunk {
                task_id: tid_log.clone(),
                seq: s,
                stream,
                line,
                ts: now_ts(),
            }).is_err() {
                break;
            }
        }
    });

    let res = match task.payload {
        TaskKind::Shell { cmd, shell } => {
            exec::exec_shell(
                &task.task_id, cfg.security_mode, &workdir, &cmd, shell.as_deref(),
                &task.env, &task.secrets, task.timeout_secs, &mut cancel_rx, &log_tx,
            ).await
        }
        TaskKind::Plugin { action_id, params } => {
            let list = plugin::scan_plugins(&cfg.plugins_dir, cfg.verify_plugin_sha256);
            *plugins.lock().await = list.clone();
            plugin::run_plugin(
                &task.task_id, &list, &action_id, &params, &workdir,
                &task.env, &task.secrets, task.timeout_secs, &mut cancel_rx, &log_tx,
            ).await
        }
        TaskKind::GitCheckout { repo_url, branch, git_token } => {
            git_file::git_checkout(&task.task_id, &workdir, &repo_url, &branch, git_token.as_deref(), &mut cancel_rx, &log_tx).await
        }
        TaskKind::FetchSource { download_url, task_token } => {
            git_file::fetch_source(&task.task_id, &cfg.server_url, &download_url, &task_token, &workdir, &log_tx).await
        }
        TaskKind::CollectFiles { patterns, upload_url, task_token } => {
            git_file::collect_and_upload_files(&task.task_id, &cfg.server_url, &upload_url, &task_token, &workdir, &patterns, &log_tx).await
        }
        TaskKind::Cleanup => {
            let _ = tokio::fs::remove_dir_all(&workdir).await;
            TaskResultPayload {
                task_id: task.task_id.clone(),
                exit_code: 0,
                error: None,
                outputs: BTreeMap::new(),
                duration_ms: 0,
            }
        }
    };

    drop(log_tx);
    let _ = fwd.await;
    res
}
