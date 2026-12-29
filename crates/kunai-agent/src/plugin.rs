use kunai_agent_proto::{PluginActionSpec, PluginSpec, TaskResultPayload};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
};

use crate::exec::{build_child_path, decode_line, mask_secrets};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub os: Vec<String>,
    pub entry: Vec<String>,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub actions: Vec<PluginActionSpec>,
}

#[derive(Debug, Clone)]
pub struct LoadedPlugin {
    pub spec: PluginSpec,
    pub dir: PathBuf,
    pub entry: Vec<String>,
}

fn is_safe_plugin_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件 {} 失败: {e}", path.display()))?;
    let mut h = Sha256::new();
    h.update(&bytes);
    Ok(hex::encode(h.finalize()))
}

fn find_entry_file(plugin_dir: &Path, entry: &[String]) -> Option<PathBuf> {
    let canon_dir = plugin_dir.canonicalize().ok()?;
    for item in entry {
        if item.starts_with("./") || item.starts_with(".\\") {
            let p = plugin_dir.join(item);
            if p.is_file() {
                let canon_p = p.canonicalize().ok()?;
                if canon_p.starts_with(&canon_dir) {
                    return Some(canon_p);
                }
                return None;
            }
        }
    }
    if let Some(first) = entry.first() {
        let p = plugin_dir.join(first);
        if p.is_file() {
            let canon_p = p.canonicalize().ok()?;
            if canon_p.starts_with(&canon_dir) {
                return Some(canon_p);
            }
        }
    }
    None
}

pub fn scan_plugins(plugins_dir: &Path, verify_sha256: bool) -> Vec<LoadedPlugin> {
    let mut out = Vec::new();
    if !plugins_dir.exists() {
        return out;
    }
    let Ok(rd) = std::fs::read_dir(plugins_dir) else { return out };
    let cur_os = std::env::consts::OS.to_ascii_lowercase();
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() { continue; }
        let manifest_path = dir.join("plugin.json");
        if !manifest_path.is_file() { continue; }
        let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
            eprintln!("[plugin] 跳过 {}: 无法读取 plugin.json", dir.display());
            continue;
        };
        let manifest: PluginManifest = match serde_json::from_str(&raw) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[plugin] 跳过 {}: plugin.json 解析失败: {e}", dir.display());
                continue;
            }
        };
        if !is_safe_plugin_name(&manifest.name) {
            eprintln!("[plugin] 跳过 {}: 插件名称不合法 ({})", dir.display(), manifest.name);
            continue;
        }
        if manifest.entry.is_empty() {
            eprintln!("[plugin] 跳过 {}: entry 不能为空", manifest.name);
            continue;
        }
        if !manifest.os.is_empty() && !manifest.os.iter().any(|o| o.eq_ignore_ascii_case(&cur_os)) {
            continue;
        }
        // 检查相对脚本/二进制路径不能逃逸插件目录
        let has_rel_escape = manifest.entry.iter().any(|item| {
            if item.starts_with("./") || item.starts_with(".\\") {
                find_entry_file(&dir, std::slice::from_ref(item)).is_none()
            } else {
                false
            }
        });
        if has_rel_escape {
            eprintln!("[plugin] 跳过 {}: 入口文件路径越界或不存在", manifest.name);
            continue;
        }
        let expected_sha = manifest.sha256.trim().to_ascii_lowercase();
        if verify_sha256 || !expected_sha.is_empty() {
            if expected_sha.is_empty() {
                eprintln!("[plugin] 跳过 {}: verify_plugin_sha256 已开启，但 manifest 缺少 sha256", manifest.name);
                continue;
            }
            let Some(target_file) = find_entry_file(&dir, &manifest.entry) else {
                eprintln!("[plugin] 跳过 {}: 未找到可校验的入口文件", manifest.name);
                continue;
            };
            match sha256_file(&target_file) {
                Ok(actual) if actual == expected_sha => {}
                Ok(actual) => {
                    eprintln!("[plugin] 跳过 {}: SHA-256 校验失败（期望 {expected_sha}，实际 {actual}）", manifest.name);
                    continue;
                }
                Err(e) => {
                    eprintln!("[plugin] 跳过 {}: {e}", manifest.name);
                    continue;
                }
            }
        }
        out.push(LoadedPlugin {
            spec: PluginSpec {
                name: manifest.name,
                version: manifest.version,
                description: manifest.description,
                os: manifest.os,
                actions: manifest.actions,
            },
            dir,
            entry: manifest.entry,
        });
    }
    out.sort_by(|a, b| a.spec.name.cmp(&b.spec.name));
    out
}

pub fn resolve_plugin_action<'a>(
    plugins: &'a [LoadedPlugin],
    action_id: &str,
) -> Option<(&'a LoadedPlugin, String)> {
    let trimmed = action_id.trim();
    if let Some((pname, aid)) = trimmed.split_once(':') {
        let p = plugins.iter().find(|p| p.spec.name == pname.trim())?;
        if p.spec.actions.iter().any(|a| a.id == aid.trim()) {
            return Some((p, aid.trim().to_string()));
        }
        return None;
    }
    for p in plugins {
        if p.spec.actions.iter().any(|a| a.id == trimmed) {
            return Some((p, trimmed.to_string()));
        }
    }
    None
}

fn env_key_for_param(k: &str) -> String {
    let mut out = String::from("KF_PARAM_");
    for ch in k.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push('_');
        }
    }
    out
}

/// 执行本地插件动作：同时支持 JSON-RPC 2.0 流式协议与极简脚本模式（环境变量 + stdout 日志 + 退出码）
#[allow(clippy::too_many_arguments)]
pub async fn run_plugin(
    task_id: &str,
    plugins: &[LoadedPlugin],
    action_id: &str,
    params: &Value,
    workdir: &Path,
    env: &BTreeMap<String, String>,
    secrets: &[String],
    timeout_secs: u64,
    cancel_rx: &mut watch::Receiver<bool>,
    log_tx: &mpsc::UnboundedSender<(String, String)>,
) -> TaskResultPayload {
    let t0 = Instant::now();
    let Some((plugin, short_action)) = resolve_plugin_action(plugins, action_id) else {
        let msg = format!("未在本地插件目录找到动作「{action_id}」（请确认插件已放置且 SHA-256 校验通过）");
        let _ = log_tx.send(("stderr".into(), msg.clone()));
        return TaskResultPayload {
            task_id: task_id.to_string(),
            exit_code: 1,
            error: Some(msg),
            outputs: BTreeMap::new(),
            duration_ms: 0,
        };
    };

    let program = {
        let first = &plugin.entry[0];
        if first.starts_with("./") || first.starts_with(".\\") {
            plugin.dir.join(first).display().to_string()
        } else {
            first.clone()
        }
    };
    let mut command = Command::new(&program);
    for arg in &plugin.entry[1..] {
        if arg.starts_with("./") || arg.starts_with(".\\") {
            command.arg(plugin.dir.join(arg));
        } else {
            command.arg(arg);
        }
    }
    command
        .current_dir(workdir)
        .envs(env.iter())
        .env("KF_PLUGIN", &plugin.spec.name)
        .env("KF_ACTION", &short_action)
        .env("KF_WORKDIR", workdir.display().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(new_path) = build_child_path(env) {
        command.env("PATH", new_path);
    }
    if let Some(obj) = params.as_object() {
        for (k, v) in obj {
            let val_str = match v {
                Value::String(s) => s.clone(),
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            command.env(env_key_for_param(k), val_str);
        }
    }
    #[cfg(unix)]
    command.process_group(0);

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("启动插件 {} 失败: {e}", plugin.spec.name);
            let _ = log_tx.send(("stderr".into(), msg.clone()));
            return TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: -1,
                error: Some(msg),
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            };
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "run",
            "params": {
                "plugin": plugin.spec.name,
                "action": short_action,
                "params": params,
                "workdir": workdir.display().to_string()
            }
        });
        let _ = stdin.write_all(req.to_string().as_bytes()).await;
        let _ = stdin.write_all(b"\n").await;
        let _ = stdin.shutdown().await;
    }

    let (inner_tx, mut inner_rx) = mpsc::unbounded_channel::<(String, String)>();
    if let Some(so) = child.stdout.take() {
        let tx = inner_tx.clone();
        let secs = secrets.to_vec();
        tokio::spawn(async move {
            let mut reader = BufReader::new(so);
            let mut buf = Vec::new();
            while let Ok(n) = reader.read_until(b'\n', &mut buf).await {
                if n == 0 { break; }
                let line = mask_secrets(&decode_line(&buf), &secs);
                buf.clear();
                if tx.send(("stdout".into(), line)).is_err() { break; }
            }
        });
    }
    if let Some(se) = child.stderr.take() {
        let tx = inner_tx.clone();
        let secs = secrets.to_vec();
        tokio::spawn(async move {
            let mut reader = BufReader::new(se);
            let mut buf = Vec::new();
            while let Ok(n) = reader.read_until(b'\n', &mut buf).await {
                if n == 0 { break; }
                let line = mask_secrets(&decode_line(&buf), &secs);
                buf.clear();
                if tx.send(("stderr".into(), line)).is_err() { break; }
            }
        });
    }
    drop(inner_tx);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let mut rpc_exit: Option<i32> = None;
    let mut rpc_err: Option<String> = None;
    let mut outputs: BTreeMap<String, String> = BTreeMap::new();
    let proc_exit: Option<i32>;

    fn handle_plugin_line(
        stream: String,
        line: String,
        rpc_exit: &mut Option<i32>,
        rpc_err: &mut Option<String>,
        outputs: &mut BTreeMap<String, String>,
        log_tx: &mpsc::UnboundedSender<(String, String)>,
    ) {
        if stream == "stdout" && line.trim_start().starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v.get("jsonrpc").and_then(|x| x.as_str()) == Some("2.0") {
                    if v.get("method").and_then(|x| x.as_str()) == Some("log") {
                        let st = v.get("params").and_then(|p| p.get("stream")).and_then(|x| x.as_str()).unwrap_or("stdout");
                        let msg = v.get("params").and_then(|p| p.get("line")).and_then(|x| x.as_str()).unwrap_or("");
                        let _ = log_tx.send((st.to_string(), msg.to_string()));
                        return;
                    }
                    if v.get("id").and_then(|x| x.as_i64()) == Some(1) {
                        if let Some(res) = v.get("result") {
                            *rpc_exit = Some(res.get("exit_code").and_then(|x| x.as_i64()).unwrap_or(0) as i32);
                            if let Some(o) = res.get("outputs").and_then(|x| x.as_object()) {
                                for (k, val) in o {
                                    outputs.insert(k.clone(), val.as_str().map(str::to_string).unwrap_or_else(|| val.to_string()));
                                }
                            }
                            return;
                        }
                        if let Some(err) = v.get("error") {
                            *rpc_exit = Some(1);
                            *rpc_err = Some(err.get("message").and_then(|x| x.as_str()).map(str::to_string).unwrap_or_else(|| err.to_string()));
                            return;
                        }
                    }
                }
            }
        }
        let _ = log_tx.send((stream, line));
    }

    loop {
        if *cancel_rx.borrow() {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                unsafe { libc::kill(-(pid as i32), libc::SIGKILL); }
            }
            let _ = child.start_kill();
            proc_exit = Some(-1);
            rpc_err = Some("已取消".into());
            break;
        }
        tokio::select! {
            item = inner_rx.recv() => {
                if let Some((st, line)) = item {
                    handle_plugin_line(st, line, &mut rpc_exit, &mut rpc_err, &mut outputs, log_tx);
                }
            }
            wait = child.wait() => {
                proc_exit = Some(wait.map(|s| s.code().unwrap_or(1)).unwrap_or(-1));
                break;
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    #[cfg(unix)]
                    if let Some(pid) = child.id() {
                        unsafe { libc::kill(-(pid as i32), libc::SIGKILL); }
                    }
                    let _ = child.start_kill();
                    proc_exit = Some(-1);
                    rpc_err = Some("已取消".into());
                    break;
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    unsafe { libc::kill(-(pid as i32), libc::SIGKILL); }
                }
                let _ = child.start_kill();
                proc_exit = Some(-1);
                rpc_err = Some(format!("插件超时（>{timeout_secs}s）"));
                break;
            }
        }
    }
    while let Ok(Some((st, line))) = tokio::time::timeout(Duration::from_millis(120), inner_rx.recv()).await {
        handle_plugin_line(st, line, &mut rpc_exit, &mut rpc_err, &mut outputs, log_tx);
    }

    let final_code = rpc_exit.unwrap_or_else(|| proc_exit.unwrap_or(1));
    TaskResultPayload {
        task_id: task_id.to_string(),
        exit_code: final_code,
        error: rpc_err,
        outputs,
        duration_ms: t0.elapsed().as_millis() as i64,
    }
}

pub fn init_plugin_scaffold(plugins_dir: &Path, name: &str) -> Result<(PathBuf, String), String> {
    if !is_safe_plugin_name(name) {
        return Err("插件名只允许字母、数字、短横线与下划线".into());
    }
    let dir = plugins_dir.join(name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建插件目录失败: {e}"))?;

    #[cfg(windows)]
    let (script_name, script_body, entry) = (
        "run.ps1",
        "param()\n$req = [Console]::In.ReadToEnd()\nWrite-Output \"[plugin] action=$env:KF_ACTION target=$env:KF_PARAM_TARGET\"\n$res = @{ jsonrpc = \"2.0\"; id = 1; result = @{ exit_code = 0; outputs = @{ status = \"ok\" } } } | ConvertTo-Json -Compress\nWrite-Output $res\n",
        vec!["powershell".to_string(), "-NoProfile".to_string(), "-ExecutionPolicy".to_string(), "Bypass".to_string(), "-File".to_string(), "./run.ps1".to_string()],
    );
    #[cfg(not(windows))]
    let (script_name, script_body, entry) = (
        "run.sh",
        "#!/bin/sh\ncat >/dev/null || true\necho \"[plugin] action=${KF_ACTION} target=${KF_PARAM_TARGET:-default}\"\nprintf '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"exit_code\":0,\"outputs\":{\"status\":\"ok\"}}}\\n'\n",
        vec!["./run.sh".to_string()],
    );

    let script_path = dir.join(script_name);
    std::fs::write(&script_path, script_body).map_err(|e| format!("写入脚本失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("设置脚本执行权限失败: {e}"))?;
    }
    let sha = sha256_file(&script_path)?;
    let manifest = json!({
        "name": name,
        "version": "1.0.0",
        "description": "示例受控插件（支持 JSON-RPC 与环境变量极简模式）",
        "os": [],
        "entry": entry,
        "sha256": sha,
        "actions": [
            {
                "id": "deploy",
                "label": "执行发布",
                "description": "示例受控发布动作",
                "params": [
                    { "key": "target", "label": "目标服务", "type": "string", "required": true, "default": "api" }
                ]
            }
        ]
    });
    std::fs::write(dir.join("plugin.json"), serde_json::to_string_pretty(&manifest).unwrap())
        .map_err(|e| format!("写入 plugin.json 失败: {e}"))?;
    Ok((dir, sha))
}
