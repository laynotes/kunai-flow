use kunai_agent_proto::TaskResultPayload;
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Instant,
};
use tokio::{
    process::Command,
    sync::{mpsc, watch},
};

use crate::exec::run_command_streaming;

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn join_server_url(server_url: &str, relative_or_abs: &str) -> String {
    if relative_or_abs.starts_with("http://") || relative_or_abs.starts_with("https://") {
        relative_or_abs.to_string()
    } else {
        format!("{}/{}", server_url.trim_end_matches('/'), relative_or_abs.trim_start_matches('/'))
    }
}

pub async fn git_checkout(
    task_id: &str,
    workdir: &Path,
    repo_url: &str,
    branch: &str,
    git_token: Option<&str>,
    cancel_rx: &mut watch::Receiver<bool>,
    log_tx: &mpsc::UnboundedSender<(String, String)>,
) -> TaskResultPayload {
    if workdir.exists() {
        let _ = tokio::fs::remove_dir_all(workdir).await;
    }
    if let Some(parent) = workdir.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }

    let mut cmd = Command::new("git");
    cmd.args(["clone", "--depth", "1", "--branch", branch, "--", repo_url, &workdir.display().to_string()]);
    cmd.stdin(Stdio::null());
    cmd.env("GIT_TERMINAL_PROMPT", "0");

    let mut secrets = Vec::new();
    let mut _guard: Option<TempDirGuard> = None;
    if let Some(tok) = git_token.filter(|s| !s.is_empty()) {
        secrets.push(tok.to_string());
        let tmp = std::env::temp_dir().join(format!("kf-git-{}", uuid::Uuid::new_v4()));
        if std::fs::create_dir_all(&tmp).is_ok() {
            #[cfg(windows)]
            let askpass = {
                let p = tmp.join("askpass.cmd");
                let _ = std::fs::write(&p, "@echo off\r\necho %KF_GIT_TOKEN%\r\n");
                p
            };
            #[cfg(not(windows))]
            let askpass = {
                let p = tmp.join("askpass.sh");
                let _ = std::fs::write(&p, "#!/bin/sh\ncase \"$1\" in\n*Username*) echo \"git\";;\n*) printf '%s\\n' \"$KF_GIT_TOKEN\";;\nesac\n");
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700));
                p
            };
            cmd.env("GIT_ASKPASS", &askpass);
            cmd.env("KF_GIT_TOKEN", tok);
            _guard = Some(TempDirGuard(tmp));
        }
    }

    run_command_streaming(task_id, cmd, None, &secrets, 180, cancel_rx, log_tx).await
}

pub async fn fetch_source(
    task_id: &str,
    server_url: &str,
    download_url: &str,
    task_token: &str,
    workdir: &Path,
    log_tx: &mpsc::UnboundedSender<(String, String)>,
) -> TaskResultPayload {
    let t0 = Instant::now();
    let full = join_server_url(server_url, download_url);
    let client = reqwest::Client::new();
    let resp = match client.get(&full).bearer_auth(task_token).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            let msg = format!("下载源码包失败: HTTP {}", r.status());
            let _ = log_tx.send(("stderr".into(), msg.clone()));
            return TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 1,
                error: Some(msg),
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            };
        }
        Err(e) => {
            let msg = format!("连接控制面下载源码包失败: {e}");
            let _ = log_tx.send(("stderr".into(), msg.clone()));
            return TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 1,
                error: Some(msg),
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            };
        }
    };
    let bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => {
            return TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 1,
                error: Some(format!("读取源码包失败: {e}")),
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            };
        }
    };
    let wd = workdir.to_path_buf();
    let res = tokio::task::spawn_blocking(move || unpack_tar_gz_safe(&bytes, &wd)).await;
    match res {
        Ok(Ok(count)) => {
            let _ = log_tx.send(("stdout".into(), format!("已解压源码包（{count} 个文件）到 {}", workdir.display())));
            TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 0,
                error: None,
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            }
        }
        Ok(Err(e)) => TaskResultPayload {
            task_id: task_id.to_string(),
            exit_code: 1,
            error: Some(e),
            outputs: BTreeMap::new(),
            duration_ms: t0.elapsed().as_millis() as i64,
        },
        Err(e) => TaskResultPayload {
            task_id: task_id.to_string(),
            exit_code: 1,
            error: Some(format!("解压线程失败: {e}")),
            outputs: BTreeMap::new(),
            duration_ms: t0.elapsed().as_millis() as i64,
        },
    }
}

pub async fn collect_and_upload_files(
    task_id: &str,
    server_url: &str,
    upload_url: &str,
    task_token: &str,
    workdir: &Path,
    patterns: &[String],
    log_tx: &mpsc::UnboundedSender<(String, String)>,
) -> TaskResultPayload {
    let t0 = Instant::now();
    let wd = workdir.to_path_buf();
    let pats = patterns.to_vec();
    let packed = tokio::task::spawn_blocking(move || pack_glob_files(&wd, &pats)).await;
    let (bytes, count) = match packed {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            let _ = log_tx.send(("stderr".into(), e.clone()));
            return TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 1,
                error: Some(e),
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            };
        }
        Err(e) => {
            return TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 1,
                error: Some(format!("打包线程失败: {e}")),
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            };
        }
    };
    if count == 0 {
        let msg = format!("未匹配到文件: {}", patterns.join(", "));
        let _ = log_tx.send(("stderr".into(), msg.clone()));
        return TaskResultPayload {
            task_id: task_id.to_string(),
            exit_code: 1,
            error: Some(msg),
            outputs: BTreeMap::new(),
            duration_ms: t0.elapsed().as_millis() as i64,
        };
    }

    let full = join_server_url(server_url, upload_url);
    let client = reqwest::Client::new();
    match client
        .post(&full)
        .bearer_auth(task_token)
        .header("content-type", "application/gzip")
        .body(bytes)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {
            let _ = log_tx.send(("stdout".into(), format!("已回传 {count} 个文件到控制面")));
            TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 0,
                error: None,
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            }
        }
        Ok(r) => {
            let msg = format!("回传文件失败: HTTP {}", r.status());
            let _ = log_tx.send(("stderr".into(), msg.clone()));
            TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 1,
                error: Some(msg),
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            }
        }
        Err(e) => {
            let msg = format!("连接控制面回传文件失败: {e}");
            let _ = log_tx.send(("stderr".into(), msg.clone()));
            TaskResultPayload {
                task_id: task_id.to_string(),
                exit_code: 1,
                error: Some(msg),
                outputs: BTreeMap::new(),
                duration_ms: t0.elapsed().as_millis() as i64,
            }
        }
    }
}

fn pack_glob_files(workdir: &Path, patterns: &[String]) -> Result<(Vec<u8>, usize), String> {
    let canon_wd = workdir.canonicalize().map_err(|e| format!("工作目录不存在: {e}"))?;
    let mut files: Vec<PathBuf> = Vec::new();
    for pat in patterns {
        let full_pat = canon_wd.join(pat.trim()).to_string_lossy().to_string();
        for entry in glob::glob(&full_pat).map_err(|e| format!("glob 无效 ({pat}): {e}"))? {
            let Ok(p) = entry else { continue };
            if !p.is_file() { continue; }
            let Ok(canon_p) = p.canonicalize() else { continue };
            if !canon_p.starts_with(&canon_wd) { continue; }
            if !files.contains(&canon_p) {
                files.push(canon_p);
            }
        }
    }
    files.sort();
    let mut buf = Vec::new();
    {
        let enc = flate2::write::GzEncoder::new(&mut buf, flate2::Compression::fast());
        let mut tar = tar::Builder::new(enc);
        for f in &files {
            let rel = f.strip_prefix(&canon_wd).map_err(|e| e.to_string())?;
            tar.append_path_with_name(f, rel).map_err(|e| format!("打包 {} 失败: {e}", rel.display()))?;
        }
        tar.into_inner().map_err(|e| e.to_string())?.finish().map_err(|e| e.to_string())?;
    }
    Ok((buf, files.len()))
}

fn unpack_tar_gz_safe(bytes: &[u8], dst_dir: &Path) -> Result<usize, String> {
    if dst_dir.exists() {
        let _ = std::fs::remove_dir_all(dst_dir);
    }
    std::fs::create_dir_all(dst_dir).map_err(|e| format!("创建工作目录失败: {e}"))?;
    let canon_dst = dst_dir.canonicalize().map_err(|e| e.to_string())?;
    let dec = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
    let mut archive = tar::Archive::new(dec);
    let mut count = 0usize;
    for entry in archive.entries().map_err(|e| format!("解压源码包失败: {e}"))? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let et = entry.header().entry_type();
        if et.is_symlink() || et.is_hard_link() {
            return Err("源码包包含不允许的符号链接/硬链接".into());
        }
        let raw = entry.path().map_err(|e| e.to_string())?.into_owned();
        if raw.is_absolute() {
            return Err(format!("源码包包含非法绝对路径: {}", raw.display()));
        }
        let mut clean = PathBuf::new();
        for c in raw.components() {
            match c {
                Component::Normal(p) => clean.push(p),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(format!("源码包包含非法越界路径: {}", raw.display()));
                }
            }
        }
        if clean.as_os_str().is_empty() { continue; }
        let target = canon_dst.join(&clean);
        if !target.starts_with(&canon_dst) {
            return Err(format!("源码包路径越界: {}", raw.display()));
        }
        if et.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        } else if et.is_file() {
            if let Some(p) = target.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
            entry.unpack(&target).map_err(|e| e.to_string())?;
            count += 1;
        }
    }
    Ok(count)
}
