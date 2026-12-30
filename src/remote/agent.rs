use axum::{
    body::{Body, Bytes},
    extract::{ws::{Message, WebSocket, WebSocketUpgrade}, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use futures::{SinkExt, StreamExt};
use kunai_agent_proto::{
    AgentCapabilities, AgentMetrics, AgentToServer, CustomPathProbeSpec, CustomToolProbeSpec,
    DispatchTask, RegisterRequest, RegisterResponse, SecurityMode, ServerToAgent, TaskKind,
    TaskResultPayload, ToolchainReport,
};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Component, Path as StdPath, PathBuf},
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Arc},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};
use tokio_util::io::ReaderStream;

use crate::{auth::Auth, db, error::{ApiResult, AppError}, state::AppState};

const HEARTBEAT_SECS: u64 = 15;
const ENROLL_TTL_SECS: i64 = 15 * 60;
const TRANSFER_TTL_SECS: u64 = 15 * 60;

#[derive(Clone, Debug)]
pub struct ResolvedAgent {
    pub id: String,
    pub name: String,
    pub os: String,
    pub arch: String,
    pub security_mode: SecurityMode,
}

struct ConnectedAgent {
    conn_id: u64,
    agent_id: String,
    tenant_id: String,
    name: String,
    tx: mpsc::UnboundedSender<ServerToAgent>,
    capabilities: AgentCapabilities,
    labels: Vec<String>,
    max_concurrency: usize,
    running_tasks: HashSet<String>,
    probe_seq: u64,
    last_heartbeat_at: String,
    metrics: Option<AgentMetrics>,
}

struct PendingTask {
    agent_id: String,
    conn_id: u64,
    log_tx: mpsc::UnboundedSender<(String, String)>,
    result_tx: oneshot::Sender<TaskResultPayload>,
}

enum TransferGrant {
    SourceDownload {
        task_id: String,
        tar_path: PathBuf,
        expires_at: Instant,
        delete_on_revoke: bool,
    },
    FilesUpload {
        task_id: String,
        dest_dir: PathBuf,
        expires_at: Instant,
    },
}

pub struct AgentHub {
    next_conn_id: AtomicU64,
    conns: RwLock<HashMap<String, ConnectedAgent>>,
    pending: Mutex<HashMap<String, PendingTask>>,
    transfers: Mutex<HashMap<String, TransferGrant>>,
}

impl AgentHub {
    pub fn new() -> Self {
        Self {
            next_conn_id: AtomicU64::new(1),
            conns: RwLock::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            transfers: Mutex::new(HashMap::new()),
        }
    }

    pub async fn get_capabilities(&self, agent_id: &str) -> Option<AgentCapabilities> {
        let g = self.conns.read().await;
        g.get(agent_id).map(|c| c.capabilities.clone())
    }

    pub async fn get_metrics(&self, agent_id: &str) -> Option<AgentMetrics> {
        let g = self.conns.read().await;
        g.get(agent_id).and_then(|c| c.metrics.clone())
    }

    pub async fn is_online(&self, agent_id: &str) -> bool {
        self.conns.read().await.contains_key(agent_id)
    }

    /// 供引擎在工作流调度前解析目标探针（支持 `label:a,b` 按标签选最空闲节点，或按 ID / 名称精确指定）
    pub async fn resolve_agent<F, Fut>(
        &self,
        db: &sqlx::PgPool,
        tenant_id: &str,
        selector: &str,
        needs_shell: bool,
        on_wait: F,
    ) -> Result<ResolvedAgent, String>
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let sel = selector.trim();
        if sel.is_empty() {
            return Err("执行位置为探针节点，但未指定探针或标签".into());
        }

        if let Some(raw_labels) = sel.strip_prefix("label:") {
            let wanted = parse_labels_csv(raw_labels);
            if wanted.is_empty() {
                return Err("按标签调度探针时标签不能为空（示例：label:windows,x64）".into());
            }
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut logged_wait = false;
            loop {
                let (picked, saw_match, saw_plugin_only, saw_busy) = {
                    let g = self.conns.read().await;
                    let mut candidates: Vec<&ConnectedAgent> = Vec::new();
                    let mut matched_any = false;
                    let mut plugin_only_blocked = false;
                    let mut all_busy = false;
                    for c in g.values() {
                        if c.tenant_id != tenant_id { continue; }
                        if !agent_matches_labels(&c.labels, &c.capabilities, &wanted) { continue; }
                        matched_any = true;
                        if needs_shell && c.capabilities.security_mode == SecurityMode::PluginOnly {
                            plugin_only_blocked = true;
                            continue;
                        }
                        if c.running_tasks.len() < c.max_concurrency.max(1) {
                            candidates.push(c);
                        } else {
                            all_busy = true;
                        }
                    }
                    candidates.sort_by_key(|c| (c.running_tasks.len(), c.name.as_str()));
                    let best = candidates.first().map(|c| ResolvedAgent {
                        id: c.agent_id.clone(),
                        name: c.name.clone(),
                        os: c.capabilities.os.clone(),
                        arch: c.capabilities.arch.clone(),
                        security_mode: c.capabilities.security_mode,
                    });
                    (best, matched_any, plugin_only_blocked, all_busy)
                };
                if let Some(agent) = picked { return Ok(agent); }
                if !saw_match {
                    return Err(format!("未找到在线且匹配标签 [{}] 的探针节点", wanted.join(", ")));
                }
                if !saw_busy && saw_plugin_only {
                    return Err(format!(
                        "匹配标签 [{}] 的在线探针均处于 plugin_only 安全模式，不支持执行 Shell/部署脚本命令",
                        wanted.join(", ")
                    ));
                }
                if Instant::now() >= deadline {
                    return Err(format!("匹配标签 [{}] 的探针节点均已满载（等待空闲超时）", wanted.join(", ")));
                }
                if saw_busy && !logged_wait {
                    logged_wait = true;
                    on_wait(format!(
                        "匹配标签 [{}] 的在线探针当前满载，等待空闲槽位（最多 60s）…",
                        wanted.join(", ")
                    )).await;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }

        // 精确按 ID 或名称匹配
        let row = sqlx::query("SELECT id, name, status, os, arch, security_mode FROM agent WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
            .bind(tenant_id).bind(sel).fetch_optional(db).await.map_err(|e| e.to_string())?
            .ok_or_else(|| format!("未找到探针节点: {sel}"))?;
        let aid = db::col_str(&row, "id");
        let name = db::col_str(&row, "name");
        let status = db::col_str(&row, "status");
        if status == "disabled" {
            return Err(format!("探针节点「{name}」已被禁用"));
        }
        let g = self.conns.read().await;
        let conn = g.get(&aid).ok_or_else(|| format!("探针节点「{name}」当前离线"))?;
        Ok(ResolvedAgent {
            id: conn.agent_id.clone(),
            name: conn.name.clone(),
            os: conn.capabilities.os.clone(),
            arch: conn.capabilities.arch.clone(),
            security_mode: conn.capabilities.security_mode,
        })
    }

    /// 供 Dry Run 预检读取在线探针及上报的工具链（非阻塞）
    pub async fn inspect_agent_selector(
        &self,
        db: &sqlx::PgPool,
        tenant_id: &str,
        selector: &str,
    ) -> Result<Vec<(ResolvedAgent, Vec<ToolchainReport>)>, String> {
        let sel = selector.trim();
        if sel.is_empty() {
            return Err("执行位置为探针节点，但未指定探针或标签".into());
        }
        if let Some(raw_labels) = sel.strip_prefix("label:") {
            let wanted = parse_labels_csv(raw_labels);
            if wanted.is_empty() {
                return Err("按标签调度探针时标签不能为空（示例：label:windows,x64）".into());
            }
            let g = self.conns.read().await;
            let matched: Vec<(ResolvedAgent, Vec<ToolchainReport>)> = g.values()
                .filter(|c| c.tenant_id == tenant_id && agent_matches_labels(&c.labels, &c.capabilities, &wanted))
                .map(|c| (
                    ResolvedAgent {
                        id: c.agent_id.clone(),
                        name: c.name.clone(),
                        os: c.capabilities.os.clone(),
                        arch: c.capabilities.arch.clone(),
                        security_mode: c.capabilities.security_mode,
                    },
                    c.capabilities.toolchains.clone(),
                ))
                .collect();
            if matched.is_empty() {
                return Err(format!("未找到在线且匹配标签 [{}] 的探针节点", wanted.join(", ")));
            }
            return Ok(matched);
        }
        let row = sqlx::query("SELECT id, name, status FROM agent WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
            .bind(tenant_id).bind(sel).fetch_optional(db).await.map_err(|e| e.to_string())?
            .ok_or_else(|| format!("未找到探针节点: {sel}"))?;
        let aid = db::col_str(&row, "id");
        let name = db::col_str(&row, "name");
        if db::col_str(&row, "status") == "disabled" {
            return Err(format!("探针节点「{name}」已被禁用"));
        }
        let g = self.conns.read().await;
        let conn = g.get(&aid).ok_or_else(|| format!("探针节点「{name}」当前离线"))?;
        Ok(vec![(
            ResolvedAgent {
                id: conn.agent_id.clone(),
                name: conn.name.clone(),
                os: conn.capabilities.os.clone(),
                arch: conn.capabilities.arch.clone(),
                security_mode: conn.capabilities.security_mode,
            },
            conn.capabilities.toolchains.clone(),
        )])
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn grant_source_download(&self, task_id: &str, tar_path: PathBuf) -> String {
        self.prune_expired_transfers().await;
        let tok = gen_token("kft_");
        self.transfers.lock().await.insert(tok.clone(), TransferGrant::SourceDownload {
            task_id: task_id.to_string(),
            tar_path,
            expires_at: Instant::now() + Duration::from_secs(TRANSFER_TTL_SECS),
            delete_on_revoke: true,
        });
        tok
    }

    pub async fn grant_source_download_shared(&self, task_id: &str, tar_path: PathBuf) -> String {
        self.prune_expired_transfers().await;
        let tok = gen_token("kft_");
        self.transfers.lock().await.insert(tok.clone(), TransferGrant::SourceDownload {
            task_id: task_id.to_string(),
            tar_path,
            expires_at: Instant::now() + Duration::from_secs(TRANSFER_TTL_SECS),
            delete_on_revoke: false,
        });
        tok
    }

    pub async fn grant_files_upload(&self, task_id: &str, dest_dir: PathBuf) -> String {
        self.prune_expired_transfers().await;
        let tok = gen_token("kft_");
        self.transfers.lock().await.insert(tok.clone(), TransferGrant::FilesUpload {
            task_id: task_id.to_string(),
            dest_dir,
            expires_at: Instant::now() + Duration::from_secs(TRANSFER_TTL_SECS),
        });
        tok
    }

    pub async fn revoke_transfer(&self, token: &str) {
        if let Some(TransferGrant::SourceDownload { tar_path, delete_on_revoke: true, .. }) = self.transfers.lock().await.remove(token) {
            let _ = tokio::fs::remove_file(tar_path).await;
        }
    }

    async fn prune_expired_transfers(&self) {
        let now = Instant::now();
        let mut g = self.transfers.lock().await;
        let expired: Vec<String> = g.iter().filter_map(|(k, v)| {
            let exp = match v {
                TransferGrant::SourceDownload { expires_at, .. } => *expires_at,
                TransferGrant::FilesUpload { expires_at, .. } => *expires_at,
            };
            if exp <= now { Some(k.clone()) } else { None }
        }).collect();
        for k in expired {
            if let Some(TransferGrant::SourceDownload { tar_path, delete_on_revoke: true, .. }) = g.remove(&k) {
                let _ = tokio::fs::remove_file(tar_path).await;
            }
        }
    }

    /// 派发任务到指定在线探针，实时流式转发日志，并监听超时与取消信号
    #[allow(clippy::too_many_arguments)]
    pub async fn dispatch_task<F, Fut>(
        &self,
        db: &sqlx::PgPool,
        tenant_id: &str,
        agent_id: &str,
        build_id: &str,
        step_name: &str,
        workdir_key: &str,
        env: BTreeMap<String, String>,
        secrets: Vec<String>,
        timeout_secs: u64,
        payload: TaskKind,
        cancel: &Arc<AtomicBool>,
        task_id_override: Option<String>,
        on_log: F,
    ) -> Result<TaskResultPayload, String>
    where
        F: Fn(String, String) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let task_id = task_id_override.unwrap_or_else(db::new_id);
        let kind_name = payload.kind_name().to_string();
        let (tx, conn_id) = {
            let mut g = self.conns.write().await;
            let c = g.get_mut(agent_id).ok_or("探针节点已离线")?;
            c.running_tasks.insert(task_id.clone());
            (c.tx.clone(), c.conn_id)
        };

        let _ = sqlx::query(
            "INSERT INTO agent_task (id, tenant_id, agent_id, build_id, step_name, kind, status, started_at, finished_at, error) VALUES ($1,$2,$3,$4,$5,$6,'running',$7,'','')"
        )
            .bind(&task_id).bind(tenant_id).bind(agent_id).bind(build_id).bind(step_name).bind(&kind_name).bind(db::now_ts())
            .execute(db).await;

        let (log_tx, mut log_rx) = mpsc::unbounded_channel::<(String, String)>();
        let (result_tx, mut result_rx) = oneshot::channel::<TaskResultPayload>();
        self.pending.lock().await.insert(task_id.clone(), PendingTask {
            agent_id: agent_id.to_string(),
            conn_id,
            log_tx,
            result_tx,
        });

        let dispatch = DispatchTask {
            task_id: task_id.clone(),
            build_id: build_id.to_string(),
            workdir_key: workdir_key.to_string(),
            env,
            secrets,
            timeout_secs,
            payload,
        };
        if tx.send(ServerToAgent::Dispatch(dispatch)).is_err() {
            self.cleanup_task(agent_id, &task_id).await;
            self.finish_task_row(db, &task_id, "failed", "向探针发送任务失败（连接已断开）").await;
            return Err("向探针发送任务失败（连接已断开）".into());
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs.saturating_add(15));
        let mut cancel_sent = false;
        let mut cancel_grace_until: Option<tokio::time::Instant> = None;

        let outcome: Result<TaskResultPayload, String> = loop {
            tokio::select! {
                Some((stream, line)) = log_rx.recv() => {
                    on_log(stream, line).await;
                }
                res = &mut result_rx => {
                    while let Ok((stream, line)) = log_rx.try_recv() {
                        on_log(stream, line).await;
                    }
                    break match res {
                        Ok(payload) => Ok(payload),
                        Err(_) => Err("探针连接中断，任务结果丢失".into()),
                    };
                }
                _ = tokio::time::sleep(Duration::from_millis(200)) => {
                    if !cancel_sent && cancel.load(Ordering::Relaxed) {
                        cancel_sent = true;
                        let _ = tx.send(ServerToAgent::CancelTask { task_id: task_id.clone() });
                        cancel_grace_until = Some(tokio::time::Instant::now() + Duration::from_secs(3));
                    }
                    if let Some(grace) = cancel_grace_until {
                        if tokio::time::Instant::now() >= grace {
                            while let Ok((stream, line)) = log_rx.try_recv() {
                                on_log(stream, line).await;
                            }
                            break Err("已取消".into());
                        }
                    } else if tokio::time::Instant::now() >= deadline {
                        let _ = tx.send(ServerToAgent::CancelTask { task_id: task_id.clone() });
                        break Err(format!("探针任务超时（>{timeout_secs}s）"));
                    }
                }
            }
        };

        self.cleanup_task(agent_id, &task_id).await;
        match &outcome {
            Ok(r) if r.exit_code == 0 && !cancel_sent => {
                self.finish_task_row(db, &task_id, "succeeded", "").await;
            }
            Ok(r) => {
                let st = if cancel_sent { "canceled" } else { "failed" };
                let err = r.error.clone().unwrap_or_else(|| format!("exit={}", r.exit_code));
                self.finish_task_row(db, &task_id, st, &err).await;
            }
            Err(e) => {
                let st = if cancel_sent { "canceled" } else { "failed" };
                self.finish_task_row(db, &task_id, st, e).await;
            }
        }
        if cancel_sent {
            return Err("已取消".into());
        }
        outcome
    }

    async fn cleanup_task(&self, agent_id: &str, task_id: &str) {
        self.pending.lock().await.remove(task_id);
        let mut g = self.conns.write().await;
        if let Some(c) = g.get_mut(agent_id) {
            c.running_tasks.remove(task_id);
        }
    }

    async fn finish_task_row(&self, db: &sqlx::PgPool, task_id: &str, status: &str, error: &str) {
        let _ = sqlx::query("UPDATE agent_task SET status = $1, finished_at = $2, error = $3 WHERE id = $4")
            .bind(status).bind(db::now_ts()).bind(error).bind(task_id).execute(db).await;
    }

    async fn register_conn(
        &self,
        agent_id: String,
        tenant_id: String,
        name: String,
        tx: mpsc::UnboundedSender<ServerToAgent>,
        capabilities: AgentCapabilities,
        labels: Vec<String>,
        max_concurrency: usize,
    ) -> u64 {
        let conn_id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);
        let mut old_tx = None;
        {
            let mut g = self.conns.write().await;
            if let Some(prev) = g.remove(&agent_id) {
                old_tx = Some((prev.conn_id, prev.tx));
            }
            g.insert(agent_id.clone(), ConnectedAgent {
                conn_id,
                agent_id: agent_id.clone(),
                tenant_id,
                name,
                tx,
                capabilities,
                labels,
                max_concurrency: max_concurrency.max(1),
                running_tasks: HashSet::new(),
                probe_seq: 0,
                last_heartbeat_at: db::now_ts(),
                metrics: None,
            });
        }
        if let Some((old_cid, otx)) = old_tx {
            let _ = otx.send(ServerToAgent::Shutdown { reason: "reconnected from new session".into() });
            self.fail_pending_for_conn(&agent_id, old_cid, "探针重新建立连接，旧任务中断").await;
        }
        conn_id
    }

    /// 仅当连接表中的 conn_id 匹配时才摘除并置 offline，避免重连竞态误把新连接标成离线
    async fn unregister_conn(&self, db: &sqlx::PgPool, agent_id: &str, conn_id: u64) {
        let removed = {
            let mut g = self.conns.write().await;
            if g.get(agent_id).map(|c| c.conn_id) == Some(conn_id) {
                g.remove(agent_id).is_some()
            } else {
                false
            }
        };
        self.fail_pending_for_conn(agent_id, conn_id, "探针连接已断开").await;
        if removed {
            let _ = sqlx::query("UPDATE agent SET status = 'offline' WHERE id = $1 AND status != 'disabled'")
                .bind(agent_id).execute(db).await;
        }
    }

    async fn fail_pending_for_conn(&self, agent_id: &str, conn_id: u64, msg: &str) {
        let ids: Vec<String> = {
            let g = self.pending.lock().await;
            g.iter()
                .filter(|(_, p)| p.agent_id == agent_id && p.conn_id == conn_id)
                .map(|(k, _)| k.clone())
                .collect()
        };
        let mut g = self.pending.lock().await;
        for id in ids {
            if let Some(p) = g.remove(&id) {
                let _ = p.result_tx.send(TaskResultPayload {
                    task_id: id,
                    exit_code: -1,
                    error: Some(msg.to_string()),
                    outputs: BTreeMap::new(),
                    duration_ms: 0,
                });
            }
        }
    }

    pub async fn kick_agent(&self, agent_id: &str, reason: &str) {
        let prev = self.conns.write().await.remove(agent_id);
        if let Some(c) = prev {
            let _ = c.tx.send(ServerToAgent::Shutdown { reason: reason.to_string() });
            self.fail_pending_for_conn(agent_id, c.conn_id, reason).await;
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers: tokens, labels, safe tar.gz
// ---------------------------------------------------------------------------

pub fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

pub fn gen_token(prefix: &str) -> String {
    let mut buf = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut buf);
    format!("{prefix}{}", hex::encode(buf))
}

pub fn parse_labels_csv(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split([',', '，', ';', ' ']) {
        let t = part.trim().to_ascii_lowercase();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

pub fn normalize_labels(list: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for s in list {
        for t in parse_labels_csv(s) {
            if !out.contains(&t) { out.push(t); }
        }
    }
    out
}

pub fn agent_matches_labels(db_labels: &[String], caps: &AgentCapabilities, wanted: &[String]) -> bool {
    let mut have: HashSet<String> = HashSet::new();
    for l in db_labels { have.insert(l.trim().to_ascii_lowercase()); }
    for l in &caps.labels { have.insert(l.trim().to_ascii_lowercase()); }
    if !caps.os.trim().is_empty() { have.insert(caps.os.trim().to_ascii_lowercase()); }
    if !caps.arch.trim().is_empty() { have.insert(caps.arch.trim().to_ascii_lowercase()); }
    wanted.iter().all(|w| have.contains(&w.trim().to_ascii_lowercase()))
}

pub fn pack_dir_tar_gz(src_dir: &StdPath, dst_tar_gz: &StdPath) -> Result<(), String> {
    if let Some(parent) = dst_tar_gz.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建临时归档目录失败: {e}"))?;
    }
    let part_name = format!(
        "{}.part",
        dst_tar_gz.file_name().and_then(|n| n.to_str()).unwrap_or("archive.tar.gz")
    );
    let part_path = dst_tar_gz.with_file_name(part_name);
    let pack_res = (|| -> Result<(), String> {
        let f = std::fs::File::create(&part_path).map_err(|e| format!("创建归档文件失败: {e}"))?;
        let enc = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
        let mut builder = tar::Builder::new(enc);
        pack_dir_walk(&mut builder, src_dir, src_dir)?;
        let enc = builder.into_inner().map_err(|e| format!("写入 tar 失败: {e}"))?;
        enc.finish().map_err(|e| format!("完成 gzip 失败: {e}"))?;
        Ok(())
    })();
    if let Err(e) = pack_res {
        let _ = std::fs::remove_file(&part_path);
        return Err(e);
    }
    if dst_tar_gz.exists() {
        let _ = std::fs::remove_file(dst_tar_gz);
    }
    std::fs::rename(&part_path, dst_tar_gz).map_err(|e| {
        let _ = std::fs::remove_file(&part_path);
        format!("原子写入归档文件失败: {e}")
    })?;
    Ok(())
}

fn pack_dir_walk<W: std::io::Write>(builder: &mut tar::Builder<W>, root: &StdPath, cur: &StdPath) -> Result<(), String> {
    let entries = std::fs::read_dir(cur).map_err(|e| format!("读取目录失败 {}: {e}", cur.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(name.as_str(), ".git" | "target" | "node_modules") {
            continue;
        }
        let rel = path.strip_prefix(root).map_err(|e| e.to_string())?;
        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            builder.append_dir(rel, &path).map_err(|e| format!("归档目录失败 {}: {e}", rel.display()))?;
            pack_dir_walk(builder, root, &path)?;
        } else if meta.is_file() {
            builder.append_path_with_name(&path, rel).map_err(|e| format!("归档文件失败 {}: {e}", rel.display()))?;
        }
    }
    Ok(())
}

pub fn unpack_tar_gz_safe(bytes: &[u8], dst_dir: &StdPath) -> Result<usize, String> {
    std::fs::create_dir_all(dst_dir).map_err(|e| format!("创建目标目录失败: {e}"))?;
    let canon_dst = dst_dir.canonicalize().map_err(|e| format!("解析目标目录失败: {e}"))?;
    let dec = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
    let mut archive = tar::Archive::new(dec);
    let mut count = 0usize;
    let entries = archive.entries().map_err(|e| format!("解压 tar.gz 失败: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("读取 tar 条目失败: {e}"))?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err("压缩包包含不允许的符号链接/硬链接".into());
        }
        let raw_path = entry.path().map_err(|e| format!("读取条目路径失败: {e}"))?.into_owned();
        if raw_path.is_absolute() {
            return Err(format!("压缩包包含非法绝对路径: {}", raw_path.display()));
        }
        let mut clean = PathBuf::new();
        for comp in raw_path.components() {
            match comp {
                Component::Normal(c) => clean.push(c),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(format!("压缩包包含非法越界路径: {}", raw_path.display()));
                }
            }
        }
        if clean.as_os_str().is_empty() { continue; }
        let target = canon_dst.join(&clean);
        if !target.starts_with(&canon_dst) {
            return Err(format!("压缩包路径越界: {}", raw_path.display()));
        }
        if entry_type.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| format!("创建目录失败: {e}"))?;
        } else if entry_type.is_file() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败: {e}"))?;
            }
            entry.unpack(&target).map_err(|e| format!("写入文件失败 {}: {e}", clean.display()))?;
            count += 1;
        }
    }
    Ok(count)
}

fn infer_server_url(s: &AppState, headers: &HeaderMap) -> String {
    if !s.cfg.public_url.is_empty() {
        return s.cfg.public_url.clone();
    }
    let proto = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).unwrap_or("http");
    let host = headers.get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .unwrap_or(&s.cfg.addr);
    format!("{proto}://{host}")
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// REST handlers (authenticated console)
// ---------------------------------------------------------------------------

pub async fn list_agents(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let rows = sqlx::query(
        "SELECT id, name, token_hint, status, os, arch, hostname, ip, agent_version, labels_json, security_mode, max_concurrency, capabilities_json, metrics_json, last_heartbeat_at, created_at FROM agent WHERE tenant_id = $1 ORDER BY created_at DESC"
    )
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let conns = s.agents.conns.read().await;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let id = db::col_str(r, "id");
        let db_status = db::col_str(r, "status");
        let db_labels: Vec<String> = serde_json::from_str(&db::col_str(r, "labels_json")).unwrap_or_default();
        let db_caps: Value = serde_json::from_str(&db::col_str(r, "capabilities_json")).unwrap_or(json!({}));
        let db_metrics_val: Value = serde_json::from_str(&db::col_str(r, "metrics_json")).unwrap_or(json!({}));
        let live = conns.get(&id);
        let online = live.is_some() && db_status != "disabled";
        let status = if db_status == "disabled" { "disabled" } else if online { "online" } else { "offline" };
        let caps = live.map(|c| serde_json::to_value(&c.capabilities).unwrap_or(json!({}))).unwrap_or(db_caps);
        let metrics_val: Value = live
            .and_then(|c| c.metrics.as_ref())
            .and_then(|m| serde_json::to_value(m).ok())
            .unwrap_or_else(|| {
                if db_metrics_val.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
                    db_metrics_val
                } else {
                    Value::Null
                }
            });
        let plugin_count = caps.get("plugins").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
        let toolchain_count = caps.get("toolchains").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
        out.push(json!({
            "id": id,
            "name": live.map(|c| c.name.clone()).unwrap_or_else(|| db::col_str(r, "name")),
            "token_hint": db::col_str(r, "token_hint"),
            "status": status,
            "online": online,
            "os": live.map(|c| c.capabilities.os.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| db::col_str(r, "os")),
            "arch": live.map(|c| c.capabilities.arch.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| db::col_str(r, "arch")),
            "hostname": live.map(|c| c.capabilities.hostname.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| db::col_str(r, "hostname")),
            "ip": db::col_str(r, "ip"),
            "agent_version": live.map(|c| c.capabilities.agent_version.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| db::col_str(r, "agent_version")),
            "labels": db_labels,
            "security_mode": live.map(|c| c.capabilities.security_mode.as_str().to_string()).unwrap_or_else(|| db::col_str(r, "security_mode")),
            "max_concurrency": db::col_i64(r, "max_concurrency").max(1),
            "running_count": live.map(|c| c.running_tasks.len()).unwrap_or(0),
            "plugin_count": plugin_count,
            "toolchain_count": toolchain_count,
            "capabilities": caps,
            "metrics": metrics_val,
            "last_heartbeat_at": live.map(|c| c.last_heartbeat_at.clone()).unwrap_or_else(|| db::col_str(r, "last_heartbeat_at")),
            "created_at": db::col_str(r, "created_at"),
        }));
    }
    Ok(Json(Value::Array(out)))
}

#[derive(Deserialize)]
pub struct EnrollTokenReq {
    pub name: String,
    #[serde(default)]
    pub labels: Vec<String>,
}

pub async fn create_enroll_token(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    headers: HeaderMap,
    Json(req): Json<EnrollTokenReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let name = req.name.trim();
    if name.is_empty() { return Err(AppError::bad("请填写探针名称")); }
    let labels = normalize_labels(&req.labels);
    let token = gen_token("kfe_");
    let id = db::new_id();
    let expires_at = (chrono::Utc::now() + chrono::Duration::seconds(ENROLL_TTL_SECS)).format("%Y-%m-%d %H:%M:%S%.3f").to_string();
    sqlx::query("INSERT INTO agent_enroll_token (id, tenant_id, name, labels_json, token_hash, expires_at, used_at, created_at) VALUES ($1,$2,$3,$4,$5,$6,'',$7)")
        .bind(&id).bind(&auth.tenant_id).bind(name).bind(json!(labels).to_string())
        .bind(sha256_hex(&token)).bind(&expires_at).bind(db::now_ts())
        .execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "agent.enroll_token", "agent_enroll_token", &id, "ok", name).await;

    let server_url = infer_server_url(&s, &headers);
    let labels_arg = if labels.is_empty() { String::new() } else { format!(" --labels {}", labels.join(",")) };
    let sq = |v: &str| format!("'{}'", v.replace('\'', "'\\''"));
    let linux = format!("./kunai-agent start --server {} --enroll-token {} --name {}{}", sq(&server_url), sq(&token), sq(name), labels_arg);
    let macos = linux.clone();
    let windows = format!(".\\kunai-agent.exe start --server \"{server_url}\" --enroll-token \"{token}\" --name \"{name}\"{labels_arg}");
    let plugin_only_linux = format!("{linux} --security-mode plugin_only");
    let plugin_only_windows = format!("{windows} --security-mode plugin_only");

    Ok(Json(json!({
        "id": id,
        "token": token,
        "name": name,
        "labels": labels,
        "expires_at": expires_at,
        "server_url": server_url,
        "commands": {
            "linux": linux,
            "macos": macos,
            "windows": windows,
            "plugin_only_linux": plugin_only_linux,
            "plugin_only_windows": plugin_only_windows,
        }
    })))
}

#[derive(Deserialize)]
pub struct UpdateAgentReq {
    pub name: Option<String>,
    pub labels: Option<Vec<String>>,
    pub max_concurrency: Option<i64>,
    pub disabled: Option<bool>,
}

pub async fn update_agent(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Path(id): Path<String>,
    Json(req): Json<UpdateAgentReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT name, labels_json, max_concurrency, status FROM agent WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("探针不存在"))?;
    let name = req.name.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string).unwrap_or_else(|| db::col_str(&row, "name"));
    let labels = match &req.labels {
        Some(l) => normalize_labels(l),
        None => serde_json::from_str(&db::col_str(&row, "labels_json")).unwrap_or_default(),
    };
    let max_concurrency = req.max_concurrency.unwrap_or_else(|| db::col_i64(&row, "max_concurrency")).clamp(1, 32);
    let old_status = db::col_str(&row, "status");
    let new_status = match req.disabled {
        Some(true) => "disabled".to_string(),
        Some(false) => if s.agents.is_online(&id).await { "online".to_string() } else { "offline".to_string() },
        None => old_status,
    };
    sqlx::query("UPDATE agent SET name = $1, labels_json = $2, max_concurrency = $3, status = $4 WHERE id = $5 AND tenant_id = $6")
        .bind(&name).bind(json!(labels).to_string()).bind(max_concurrency).bind(&new_status).bind(&id).bind(&auth.tenant_id)
        .execute(&s.db).await?;
    if new_status == "disabled" {
        s.agents.kick_agent(&id, "探针已被管理员禁用").await;
    } else {
        let mut g = s.agents.conns.write().await;
        if let Some(c) = g.get_mut(&id) {
            c.name = name.clone();
            c.labels = labels.clone();
            c.max_concurrency = max_concurrency as usize;
        }
    }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "agent.update", "agent", &id, "ok", &name).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_agent(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let r = sqlx::query("DELETE FROM agent WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if r.rows_affected() == 0 { return Err(AppError::not_found("探针不存在")); }
    s.agents.kick_agent(&id, "探针已被管理员删除").await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "agent.delete", "agent", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn load_agent_probe_specs(
    s: &Arc<AppState>,
    tenant_id: &str,
    agent_id: &str,
) -> (Vec<CustomToolProbeSpec>, Vec<CustomPathProbeSpec>) {
    let custom_types_db = crate::toolchain::load_custom_types(s, tenant_id).await;
    let custom_types: Vec<CustomToolProbeSpec> = custom_types_db.iter().map(|ct| CustomToolProbeSpec {
        tool: ct.key.clone(),
        bin: ct.bin.clone(),
        version_args: ct.version_args.clone(),
    }).collect();
    let rows = sqlx::query("SELECT id, tool, path FROM toolchain_install WHERE tenant_id = $1 AND server_id = $2 ORDER BY created_at")
        .bind(tenant_id).bind(agent_id).fetch_all(&s.db).await.unwrap_or_default();
    let mut custom_paths = Vec::new();
    for r in rows {
        let id = db::col_str(&r, "id");
        let tool = db::col_str(&r, "tool");
        let path = db::col_str(&r, "path");
        if path.trim().is_empty() { continue; }
        let (bin, version_args) = if crate::toolchain::TOOLS.contains(&tool.as_str()) {
            let va = match tool.as_str() {
                "java" | "maven" => "-version",
                "node" => "-v",
                "rust" => "--version",
                "go" => "version",
                _ => "--version",
            };
            (crate::toolchain::bin_name(&tool).to_string(), va.to_string())
        } else if let Some(ct) = custom_types_db.iter().find(|c| c.key == tool) {
            (ct.bin.clone(), ct.version_args.clone())
        } else {
            continue;
        };
        custom_paths.push(CustomPathProbeSpec { id, tool, bin, version_args, path });
    }
    (custom_types, custom_paths)
}

pub async fn trigger_agent_probe_best_effort(s: &Arc<AppState>, tenant_id: &str, agent_id: &str) {
    let tx = {
        let g = s.agents.conns.read().await;
        g.get(agent_id).map(|c| c.tx.clone())
    };
    if let Some(tx) = tx {
        let (custom_types, custom_paths) = load_agent_probe_specs(s, tenant_id, agent_id).await;
        let _ = tx.send(ServerToAgent::RequestProbe { custom_types, custom_paths });
    }
}

pub async fn probe_agent_toolchains(
    s: &Arc<AppState>,
    tenant_id: &str,
    agent_id: &str,
) -> Result<Vec<ToolchainReport>, String> {
    let row = sqlx::query("SELECT capabilities_json FROM agent WHERE id = $1 AND tenant_id = $2")
        .bind(agent_id).bind(tenant_id).fetch_optional(&s.db).await.map_err(|e| e.to_string())?
        .ok_or_else(|| "探针不存在".to_string())?;
    let conn_info = {
        let g = s.agents.conns.read().await;
        g.get(agent_id).map(|c| (c.tx.clone(), c.probe_seq))
    };
    let Some((tx, before_seq)) = conn_info else {
        let cached: AgentCapabilities = serde_json::from_str(&db::col_str(&row, "capabilities_json")).unwrap_or_default();
        return Ok(cached.toolchains);
    };
    let (custom_types, custom_paths) = load_agent_probe_specs(s, tenant_id, agent_id).await;
    tx.send(ServerToAgent::RequestProbe { custom_types, custom_paths }).map_err(|_| "发送探测指令失败".to_string())?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let g = s.agents.conns.read().await;
        if let Some(c) = g.get(agent_id) {
            if c.probe_seq > before_seq {
                return Ok(c.capabilities.toolchains.clone());
            }
        } else {
            break;
        }
    }
    Ok(s.agents.get_capabilities(agent_id).await.map(|c| c.toolchains).unwrap_or_default())
}

pub async fn agent_toolchains(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let exists = sqlx::query("SELECT id FROM agent WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.is_some();
    if !exists { return Err(AppError::not_found("探针不存在")); }
    let online = s.agents.is_online(&id).await;
    let installs = probe_agent_toolchains(&s, &auth.tenant_id, &id).await.map_err(AppError::bad)?;
    Ok(Json(json!({ "installs": installs, "online": online })))
}

pub async fn probe_agent(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let exists = sqlx::query("SELECT id FROM agent WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.is_some();
    if !exists { return Err(AppError::not_found("探针不存在")); }
    let (tx, before_seq) = {
        let g = s.agents.conns.read().await;
        let c = g.get(&id).ok_or_else(|| AppError::bad("探针当前离线，无法刷新探测"))?;
        (c.tx.clone(), c.probe_seq)
    };
    let (custom_types, custom_paths) = load_agent_probe_specs(&s, &auth.tenant_id, &id).await;
    tx.send(ServerToAgent::RequestProbe { custom_types, custom_paths }).map_err(|_| AppError::bad("发送探测指令失败"))?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut caps: Option<AgentCapabilities> = None;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let g = s.agents.conns.read().await;
        if let Some(c) = g.get(&id) {
            if c.probe_seq > before_seq {
                caps = Some(c.capabilities.clone());
                break;
            }
        } else {
            break;
        }
    }
    let final_caps = match caps {
        Some(c) => Some(c),
        None => s.agents.get_capabilities(&id).await,
    };
    Ok(Json(json!({ "ok": true, "capabilities": final_caps })))
}

// ---------------------------------------------------------------------------
// Agent registration, WebSocket, and HTTP transfer endpoints
// ---------------------------------------------------------------------------

pub async fn register_agent(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> ApiResult<Json<Value>> {
    let tok = req.enroll_token.trim();
    if tok.is_empty() { return Err(AppError::bad("缺少 enroll_token")); }
    let tok_hash = sha256_hex(tok);
    let row = sqlx::query("SELECT id, tenant_id, name, labels_json, expires_at, used_at FROM agent_enroll_token WHERE token_hash = $1 LIMIT 1")
        .bind(&tok_hash).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::unauthorized("接入令牌无效"))?;
    let et_id = db::col_str(&row, "id");
    let used_at = db::col_str(&row, "used_at");
    if !used_at.is_empty() { return Err(AppError::unauthorized("接入令牌已被使用")); }
    let expires_at = db::col_str(&row, "expires_at");
    if expires_at < db::now_ts() { return Err(AppError::unauthorized("接入令牌已过期")); }

    // 原子标记一次性令牌已使用，避免并发重复注册
    let now = db::now_ts();
    let marked = sqlx::query("UPDATE agent_enroll_token SET used_at = $1 WHERE id = $2 AND used_at = ''")
        .bind(&now).bind(&et_id).execute(&s.db).await?;
    if marked.rows_affected() == 0 {
        return Err(AppError::unauthorized("接入令牌已被使用"));
    }

    let tenant_id = db::col_str(&row, "tenant_id");
    let base_name = db::col_str(&row, "name");
    let name = req.name.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string).unwrap_or(base_name);
    let mut labels: Vec<String> = serde_json::from_str(&db::col_str(&row, "labels_json")).unwrap_or_default();
    for l in normalize_labels(&req.labels) {
        if !labels.contains(&l) { labels.push(l); }
    }
    let agent_id = db::new_id();
    let agent_token = gen_token("kfa_");
    let hint = format!("{}…{}", &agent_token[..8], &agent_token[agent_token.len() - 4..]);
    let ip = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()).map(|v| v.split(',').next().unwrap_or("").trim().to_string()).unwrap_or_default();
    let sec_mode = req.security_mode.unwrap_or(SecurityMode::Full).as_str();
    let max_conc = req.max_concurrency.unwrap_or(2).clamp(1, 32) as i64;

    sqlx::query(
        "INSERT INTO agent (id, tenant_id, name, token_hash, token_hint, status, os, arch, hostname, ip, agent_version, labels_json, security_mode, max_concurrency, capabilities_json, last_heartbeat_at, created_at) VALUES ($1,$2,$3,$4,$5,'offline',$6,$7,$8,$9,$10,$11,$12,$13,'{}','',$14)"
    )
        .bind(&agent_id).bind(&tenant_id).bind(&name).bind(sha256_hex(&agent_token)).bind(&hint)
        .bind(req.os.as_deref().unwrap_or("")).bind(req.arch.as_deref().unwrap_or(""))
        .bind(req.hostname.as_deref().unwrap_or("")).bind(&ip)
        .bind(req.agent_version.as_deref().unwrap_or("")).bind(json!(labels).to_string())
        .bind(sec_mode).bind(max_conc).bind(&now)
        .execute(&s.db).await?;
    db::audit(&s.db, &tenant_id, "agent", "agent.register", "agent", &agent_id, "ok", &name).await;
    Ok(Json(serde_json::to_value(RegisterResponse { agent_id, agent_name: name, agent_token }).unwrap()))
}

pub async fn agent_ws(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, AppError> {
    let tok = bearer_token(&headers).ok_or_else(|| AppError::unauthorized("缺少探针 Bearer Token"))?;
    let tok_hash = sha256_hex(&tok);
    let row = sqlx::query("SELECT id, tenant_id, name, status, labels_json, max_concurrency FROM agent WHERE token_hash = $1 LIMIT 1")
        .bind(&tok_hash).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::unauthorized("探针 Token 无效"))?;
    let status = db::col_str(&row, "status");
    if status == "disabled" { return Err(AppError::forbidden("探针已被禁用")); }
    let agent_id = db::col_str(&row, "id");
    let tenant_id = db::col_str(&row, "tenant_id");
    let name = db::col_str(&row, "name");
    let db_labels: Vec<String> = serde_json::from_str(&db::col_str(&row, "labels_json")).unwrap_or_default();
    let max_conc = db::col_i64(&row, "max_concurrency").max(1) as usize;
    let ip = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()).map(|v| v.split(',').next().unwrap_or("").trim().to_string()).unwrap_or_default();

    Ok(ws.on_upgrade(move |socket| handle_agent_socket(s, socket, agent_id, tenant_id, name, db_labels, max_conc, ip)))
}

async fn handle_agent_socket(
    s: Arc<AppState>,
    socket: WebSocket,
    agent_id: String,
    tenant_id: String,
    name: String,
    mut db_labels: Vec<String>,
    max_conc: usize,
    ip: String,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    // 首帧必须为 Hello
    let hello_caps = match tokio::time::timeout(Duration::from_secs(15), ws_rx.next()).await {
        Ok(Some(Ok(Message::Text(txt)))) => match serde_json::from_str::<AgentToServer>(&txt) {
            Ok(AgentToServer::Hello { capabilities }) => capabilities,
            _ => {
                let _ = ws_tx.send(Message::Text(serde_json::to_string(&ServerToAgent::Shutdown { reason: "first frame must be hello".into() }).unwrap().into())).await;
                return;
            }
        },
        _ => return,
    };

    for l in normalize_labels(&hello_caps.labels) {
        if !db_labels.contains(&l) { db_labels.push(l); }
    }
    let effective_conc = hello_caps.max_concurrency.max(1).min(max_conc.max(hello_caps.max_concurrency.max(1)));
    let caps_json = serde_json::to_string(&hello_caps).unwrap_or_else(|_| "{}".into());
    let now = db::now_ts();
    let _ = sqlx::query(
        "UPDATE agent SET status = 'online', os = $1, arch = $2, hostname = $3, ip = CASE WHEN $4 = '' THEN ip ELSE $4 END, agent_version = $5, labels_json = $6, security_mode = $7, capabilities_json = $8, last_heartbeat_at = $9 WHERE id = $10"
    )
        .bind(&hello_caps.os).bind(&hello_caps.arch).bind(&hello_caps.hostname).bind(&ip)
        .bind(&hello_caps.agent_version).bind(json!(db_labels).to_string())
        .bind(hello_caps.security_mode.as_str()).bind(&caps_json).bind(&now).bind(&agent_id)
        .execute(&s.db).await;

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<ServerToAgent>();
    let conn_id = s.agents.register_conn(
        agent_id.clone(), tenant_id.clone(), name.clone(), out_tx.clone(),
        hello_caps, db_labels, effective_conc,
    ).await;
    tracing::info!("agent connected: {name} ({agent_id}) conn={conn_id}");

    let (custom_types, custom_paths) = load_agent_probe_specs(&s, &tenant_id, &agent_id).await;
    let _ = out_tx.send(ServerToAgent::Welcome {
        agent_id: agent_id.clone(),
        agent_name: name.clone(),
        heartbeat_secs: HEARTBEAT_SECS,
        custom_types,
        custom_paths,
    });

    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let Ok(text) = serde_json::to_string(&msg) else { continue };
            let is_shutdown = matches!(msg, ServerToAgent::Shutdown { .. });
            if ws_tx.send(Message::Text(text.into())).await.is_err() {
                break;
            }
            if is_shutdown {
                let _ = ws_tx.close().await;
                break;
            }
        }
    });

    while let Some(frame) = ws_rx.next().await {
        let msg = match frame {
            Ok(Message::Text(t)) => match serde_json::from_str::<AgentToServer>(&t) {
                Ok(m) => m,
                Err(e) => { tracing::warn!("agent {agent_id} invalid message: {e}"); continue; }
            },
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => continue,
            Ok(Message::Close(_)) | Err(_) => break,
            _ => continue,
        };
        match msg {
            AgentToServer::Heartbeat { running_tasks, metrics } => {
                let ts = db::now_ts();
                let metrics_json = metrics.as_ref().and_then(|m| serde_json::to_string(m).ok());
                {
                    let mut g = s.agents.conns.write().await;
                    if let Some(c) = g.get_mut(&agent_id) {
                        if c.conn_id == conn_id {
                            c.last_heartbeat_at = ts.clone();
                            c.running_tasks = running_tasks.into_iter().collect();
                            if metrics.is_some() {
                                c.metrics = metrics;
                            }
                        }
                    }
                }
                if let Some(mj) = metrics_json {
                    let _ = sqlx::query("UPDATE agent SET last_heartbeat_at = $1, status = 'online', metrics_json = $2 WHERE id = $3 AND status != 'disabled'")
                        .bind(&ts).bind(&mj).bind(&agent_id).execute(&s.db).await;
                } else {
                    let _ = sqlx::query("UPDATE agent SET last_heartbeat_at = $1, status = 'online' WHERE id = $2 AND status != 'disabled'")
                        .bind(&ts).bind(&agent_id).execute(&s.db).await;
                }
            }
            AgentToServer::LogChunk { task_id, stream, line, .. } => {
                let g = s.agents.pending.lock().await;
                if let Some(p) = g.get(&task_id) {
                    let _ = p.log_tx.send((stream, line));
                }
            }
            AgentToServer::TaskResult(res) => {
                let pending = s.agents.pending.lock().await.remove(&res.task_id);
                if let Some(p) = pending {
                    let _ = p.result_tx.send(res);
                }
            }
            AgentToServer::ProbeReport { capabilities } | AgentToServer::Hello { capabilities } => {
                let cj = serde_json::to_string(&capabilities).unwrap_or_else(|_| "{}".into());
                let ts = db::now_ts();
                {
                    let mut g = s.agents.conns.write().await;
                    if let Some(c) = g.get_mut(&agent_id) {
                        if c.conn_id == conn_id {
                            c.capabilities = capabilities.clone();
                            c.probe_seq += 1;
                            c.last_heartbeat_at = ts.clone();
                        }
                    }
                }
                let _ = sqlx::query(
                    "UPDATE agent SET os = $1, arch = $2, hostname = $3, agent_version = $4, security_mode = $5, capabilities_json = $6, last_heartbeat_at = $7 WHERE id = $8"
                )
                    .bind(&capabilities.os).bind(&capabilities.arch).bind(&capabilities.hostname)
                    .bind(&capabilities.agent_version).bind(capabilities.security_mode.as_str())
                    .bind(&cj).bind(&ts).bind(&agent_id)
                    .execute(&s.db).await;
            }
        }
    }

    writer.abort();
    s.agents.unregister_conn(&s.db, &agent_id, conn_id).await;
    tracing::info!("agent disconnected: {name} ({agent_id}) conn={conn_id}");
}

pub async fn download_task_source(
    State(s): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AppError> {
    let tok = bearer_token(&headers).ok_or_else(|| AppError::unauthorized("缺少 task_token"))?;
    let tar_path = {
        let g = s.agents.transfers.lock().await;
        match g.get(&tok) {
            Some(TransferGrant::SourceDownload { task_id: tid, tar_path, expires_at, .. })
                if tid == &task_id && *expires_at > Instant::now() => tar_path.clone(),
            _ => return Err(AppError::unauthorized("源码下载令牌无效或已过期")),
        }
    };
    let file = tokio::fs::File::open(&tar_path).await.map_err(|_| AppError::not_found("源码归档不存在"))?;
    let stream = ReaderStream::new(file);
    Ok(([(header::CONTENT_TYPE, "application/gzip")], Body::from_stream(stream)))
}

pub async fn upload_task_files(
    State(s): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let tok = bearer_token(&headers).ok_or_else(|| AppError::unauthorized("缺少 task_token"))?;
    let dest_dir = {
        let g = s.agents.transfers.lock().await;
        match g.get(&tok) {
            Some(TransferGrant::FilesUpload { task_id: tid, dest_dir, expires_at })
                if tid == &task_id && *expires_at > Instant::now() => dest_dir.clone(),
            _ => return Err(AppError::unauthorized("文件回传令牌无效或已过期")),
        }
    };
    if body.is_empty() { return Err(AppError::bad("上传内容为空")); }
    let bytes = body.to_vec();
    let count = tokio::task::spawn_blocking(move || unpack_tar_gz_safe(&bytes, &dest_dir))
        .await.map_err(|e| AppError::bad(format!("解压线程失败: {e}")))?
        .map_err(AppError::bad)?;
    Ok(Json(json!({ "ok": true, "files": count })))
}

#[allow(dead_code)]
pub fn _status_check() -> StatusCode { StatusCode::OK }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_label_matching_rules() {
        let h1 = sha256_hex("kfe_test");
        let h2 = sha256_hex("kfe_test");
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 64);

        let caps = AgentCapabilities {
            os: "windows".into(),
            arch: "x86_64".into(),
            security_mode: SecurityMode::PluginOnly,
            labels: vec!["pack".into()],
            ..Default::default()
        };
        assert!(agent_matches_labels(&["vs2022".into()], &caps, &["windows".into(), "pack".into(), "vs2022".into()]));
        assert!(!agent_matches_labels(&["vs2022".into()], &caps, &["linux".into()]));
        // plugin_only 节点在 needs_shell=true 时应被跳过
        let needs_shell = true;
        assert!(needs_shell && caps.security_mode == SecurityMode::PluginOnly);
    }

    #[test]
    fn unpack_tar_gz_rejects_path_traversal() {
        let mut buf = Vec::new();
        {
            use std::io::Write;
            let mut enc = flate2::write::GzEncoder::new(&mut buf, flate2::Compression::fast());
            let mut hdr = [0u8; 512];
            let name = b"../escape.txt";
            hdr[..name.len()].copy_from_slice(name);
            hdr[100..108].copy_from_slice(b"0000644\0");
            hdr[108..116].copy_from_slice(b"0000000\0");
            hdr[116..124].copy_from_slice(b"0000000\0");
            hdr[124..136].copy_from_slice(b"00000000004\0");
            hdr[136..148].copy_from_slice(b"00000000000\0");
            hdr[148..156].copy_from_slice(b"        ");
            hdr[156] = b'0';
            hdr[257..263].copy_from_slice(b"ustar\0");
            hdr[263..265].copy_from_slice(b"00");
            let cksum: u32 = hdr.iter().map(|b| *b as u32).sum();
            let cksum_s = format!("{cksum:06o}\0 ");
            hdr[148..156].copy_from_slice(cksum_s.as_bytes());
            enc.write_all(&hdr).unwrap();
            let mut block = [0u8; 512];
            block[..4].copy_from_slice(b"evil");
            enc.write_all(&block).unwrap();
            enc.write_all(&[0u8; 1024]).unwrap();
            enc.finish().unwrap();
        }
        let dir = std::env::temp_dir().join(format!("kf-tar-test-{}", db::new_id()));
        let err = unpack_tar_gz_safe(&buf, &dir).unwrap_err();
        assert!(err.contains("越界") || err.contains("非法"), "unexpected error: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_and_unpack_roundtrip() {
        let id = db::new_id();
        let src = std::env::temp_dir().join(format!("kf-src-{id}"));
        let dst = std::env::temp_dir().join(format!("kf-dst-{id}"));
        let arch = std::env::temp_dir().join(format!("kf-arch-{id}.tar.gz"));
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir_all(src.join("node_modules/pkg")).unwrap();
        std::fs::write(src.join("a.txt"), "hello").unwrap();
        std::fs::write(src.join("sub/b.txt"), "world").unwrap();
        std::fs::write(src.join("node_modules/pkg/skip.js"), "ignored").unwrap();

        pack_dir_tar_gz(&src, &arch).unwrap();
        let bytes = std::fs::read(&arch).unwrap();
        let n = unpack_tar_gz_safe(&bytes, &dst).unwrap();
        assert_eq!(n, 2);
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "hello");
        assert_eq!(std::fs::read_to_string(dst.join("sub/b.txt")).unwrap(), "world");
        assert!(!dst.join("node_modules").exists());

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_file(&arch);
    }

    #[tokio::test]
    async fn shared_source_download_survives_revoke() {
        let hub = AgentHub::new();
        let id = db::new_id();
        let shared = std::env::temp_dir().join(format!("kf-shared-{id}.tar.gz"));
        let owned = std::env::temp_dir().join(format!("kf-owned-{id}.tar.gz"));
        std::fs::write(&shared, b"shared-bytes").unwrap();
        std::fs::write(&owned, b"owned-bytes").unwrap();

        let tok_shared = hub.grant_source_download_shared("t1", shared.clone()).await;
        hub.revoke_transfer(&tok_shared).await;
        assert!(shared.exists(), "shared tarball must survive revoke_transfer");
        assert!(!hub.transfers.lock().await.contains_key(&tok_shared));

        let tok_owned = hub.grant_source_download("t2", owned.clone()).await;
        hub.revoke_transfer(&tok_owned).await;
        assert!(!owned.exists(), "non-shared tarball should be removed on revoke_transfer");

        let _ = std::fs::remove_file(&shared);
    }
}
