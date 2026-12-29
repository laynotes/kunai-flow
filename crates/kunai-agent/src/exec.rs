use kunai_agent_proto::{SecurityMode, TaskResultPayload};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
};

/// 解码子进程输出行：优先 UTF-8，失败则按 GBK（Windows 中文 CMD/PowerShell）兜底，去掉末尾换行
pub fn decode_line(bytes: &[u8]) -> String {
    let trimmed = strip_crlf(bytes);
    if let Ok(s) = std::str::from_utf8(trimmed) {
        return s.to_string();
    }
    let (cow, _) = encoding_rs::GBK.decode_without_bom_handling(trimmed);
    cow.into_owned()
}

fn strip_crlf(mut b: &[u8]) -> &[u8] {
    while let Some(&last) = b.last() {
        if last == b'\n' || last == b'\r' {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    b
}

pub fn mask_secrets(line: &str, secrets: &[String]) -> String {
    let mut out = line.to_string();
    for s in secrets {
        if s.len() >= 4 && out.contains(s.as_str()) {
            out = out.replace(s.as_str(), "***");
        }
    }
    out
}

pub fn build_child_path(env: &BTreeMap<String, String>) -> Option<OsString> {
    let extra = env.get("KF_TOOLCHAIN_BIN").filter(|s| !s.is_empty())?;
    let mut dirs: Vec<PathBuf> = std::env::split_paths(extra).collect();
    if let Some(cur) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&cur));
    }
    std::env::join_paths(dirs).ok()
}

#[cfg(windows)]
pub fn find_git_bash_windows() -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(pf) = std::env::var("ProgramFiles") {
        candidates.push(format!("{pf}\\Git\\bin\\bash.exe"));
        candidates.push(format!("{pf}\\Git\\usr\\bin\\bash.exe"));
    }
    if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
        candidates.push(format!("{pf86}\\Git\\bin\\bash.exe"));
    }
    if let Ok(la) = std::env::var("LOCALAPPDATA") {
        candidates.push(format!("{la}\\Programs\\Git\\bin\\bash.exe"));
    }
    candidates.into_iter().find(|c| Path::new(c).is_file())
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn find_git_bash_windows() -> Option<String> {
    None
}

pub fn build_env_prelude(env: &BTreeMap<String, String>, shell_opt: Option<&str>, is_windows: bool) -> String {
    let bin = env.get("KF_TOOLCHAIN_BIN").map(String::as_str).unwrap_or("").trim();
    let jh = env.get("JAVA_HOME").map(String::as_str).unwrap_or("").trim();
    if bin.is_empty() && jh.is_empty() {
        return String::new();
    }
    let choice = shell_opt.unwrap_or("auto").trim().to_ascii_lowercase();
    let sq_posix = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let sq_ps = |s: &str| format!("'{}'", s.replace('\'', "''"));

    if is_windows {
        let resolved = if choice.is_empty() || choice == "auto" { "powershell" } else { choice.as_str() };
        match resolved {
            "cmd" => {
                let mut pre = String::new();
                if !bin.is_empty() { pre.push_str(&format!("set \"PATH={bin};%PATH%\" & ")); }
                if !jh.is_empty() { pre.push_str(&format!("set \"JAVA_HOME={jh}\" & ")); }
                pre
            }
            "bash" | "sh" => {
                let mut pre = String::new();
                if !bin.is_empty() { pre.push_str(&format!("export PATH={}:\"$PATH\"; ", sq_posix(&bin.replace('\\', "/")))); }
                if !jh.is_empty() { pre.push_str(&format!("export JAVA_HOME={}; ", sq_posix(&jh.replace('\\', "/")))); }
                pre
            }
            _ => {
                let mut pre = String::new();
                if !bin.is_empty() { pre.push_str(&format!("$env:PATH = {} + ';' + $env:PATH; ", sq_ps(bin))); }
                if !jh.is_empty() { pre.push_str(&format!("$env:JAVA_HOME = {}; ", sq_ps(jh))); }
                pre
            }
        }
    } else if choice == "pwsh" {
        let mut pre = String::new();
        if !bin.is_empty() { pre.push_str(&format!("$env:PATH = {} + ':' + $env:PATH; ", sq_ps(bin))); }
        if !jh.is_empty() { pre.push_str(&format!("$env:JAVA_HOME = {}; ", sq_ps(jh))); }
        pre
    } else {
        let mut pre = String::new();
        if !bin.is_empty() { pre.push_str(&format!("export PATH={}:\"$PATH\"; ", sq_posix(bin))); }
        if !jh.is_empty() { pre.push_str(&format!("export JAVA_HOME={}; ", sq_posix(jh))); }
        pre
    }
}

pub fn resolve_shell_for(
    shell_opt: Option<&str>,
    cmd: &str,
    is_windows: bool,
    has_pwsh: bool,
) -> &'static str {
    let choice = shell_opt.unwrap_or("").trim().to_ascii_lowercase();
    match choice.as_str() {
        "powershell" => "powershell",
        "pwsh" => "pwsh",
        "cmd" => "cmd",
        "bash" => "bash",
        "sh" => "sh",
        _ => {
            let line = cmd
                .lines()
                .map(str::trim)
                .find(|t| !t.is_empty() && (!t.starts_with('#') || t.starts_with("#!")))
                .unwrap_or("");
            let low = line.to_ascii_lowercase();
            if !is_windows {
                let first = line.split_whitespace().next().unwrap_or("").trim_matches(|c| matches!(c, '"' | '\''));
                if first.to_ascii_lowercase().ends_with(".ps1") && has_pwsh {
                    "pwsh"
                } else {
                    "bash"
                }
            } else {
                let mut is_posix = low.starts_with("#!/bin/bash")
                    || low.starts_with("#!/bin/sh")
                    || low.starts_with("#!/usr/bin/env bash")
                    || low.starts_with("#!/usr/bin/env sh")
                    || [
                        "bash ", "sh ", "export ", "set -e", "set -u", "set -o ", "set -x",
                        "source ", "chmod ", "mkdir -p ", "rm -rf ",
                    ].iter().any(|p| low.starts_with(p));
                if !is_posix && line.starts_with("./") {
                    let first = line.split_whitespace().next().unwrap_or("").trim_matches(|c| matches!(c, '"' | '\''));
                    let fl = first.to_ascii_lowercase();
                    if !(fl.ends_with(".ps1") || fl.ends_with(".bat") || fl.ends_with(".cmd")) {
                        is_posix = true;
                    }
                }
                if is_posix {
                    "bash"
                } else if has_pwsh {
                    "pwsh"
                } else {
                    "powershell"
                }
            }
        }
    }
}

pub fn build_shell_command(cmd: &str, shell_opt: Option<&str>) -> Command {
    let choice = shell_opt.unwrap_or("auto").trim().to_ascii_lowercase();
    #[cfg(windows)]
    {
        let resolved = if choice.is_empty() || choice == "auto" {
            if crate::probe::find_in_path("pwsh").is_some() { "pwsh" } else { "powershell" }
        } else {
            choice.as_str()
        };
        match resolved {
            "pwsh" => {
                let mut c = Command::new("pwsh");
                let script = format!(
                    "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); $OutputEncoding = [System.Text.UTF8Encoding]::new(); {cmd}"
                );
                c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]);
                c
            }
            "powershell" => {
                let mut c = Command::new("powershell");
                let script = format!(
                    "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); $OutputEncoding = [System.Text.UTF8Encoding]::new(); {cmd}"
                );
                c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]);
                c
            }
            "cmd" => {
                let mut c = Command::new("cmd");
                c.args(["/C", &format!("chcp 65001 >nul & {cmd}")]);
                c
            }
            "bash" | "sh" => {
                let bash = find_git_bash_windows().unwrap_or_else(|| "bash".to_string());
                let mut c = Command::new(bash);
                c.args(["-lc", cmd]);
                c
            }
            _ => {
                let mut c = Command::new("powershell");
                c.args(["-NoProfile", "-NonInteractive", "-Command", cmd]);
                c
            }
        }
    }
    #[cfg(not(windows))]
    {
        match choice.as_str() {
            "sh" => {
                let mut c = Command::new("sh");
                c.args(["-c", cmd]);
                c
            }
            "pwsh" => {
                let mut c = Command::new("pwsh");
                c.args(["-NoProfile", "-NonInteractive", "-Command", cmd]);
                c
            }
            _ => {
                let mut c = Command::new("bash");
                c.args(["-lc", cmd]);
                c
            }
        }
    }
}

#[cfg(windows)]
struct WinJob(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
unsafe impl Send for WinJob {}
#[cfg(windows)]
impl Drop for WinJob {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0); }
        }
    }
}

#[cfg(windows)]
fn attach_kill_on_close_job(child: &tokio::process::Child) -> Option<WinJob> {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    let raw_handle = child.raw_handle()?;
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() { return None; }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            windows_sys::Win32::Foundation::CloseHandle(job);
            return None;
        }
        let assigned = AssignProcessToJobObject(job, raw_handle as _);
        if assigned == 0 {
            windows_sys::Win32::Foundation::CloseHandle(job);
            return None;
        }
        Some(WinJob(job))
    }
}

async fn kill_process_tree(child: &mut tokio::process::Child, #[cfg(windows)] job: &mut Option<WinJob>) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL); }
        }
        let _ = child.start_kill();
    }
    #[cfg(windows)]
    {
        *job = None; // KILL_ON_JOB_CLOSE terminates entire descendant process tree
        let _ = child.start_kill();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = child.start_kill();
    }
}

/// 在指定工作目录执行 Shell 命令（受 security_mode 硬性拦截）
#[allow(clippy::too_many_arguments)]
pub async fn exec_shell(
    task_id: &str,
    security_mode: SecurityMode,
    workdir: &Path,
    cmd: &str,
    shell_opt: Option<&str>,
    env: &BTreeMap<String, String>,
    secrets: &[String],
    timeout_secs: u64,
    cancel_rx: &mut watch::Receiver<bool>,
    log_tx: &mpsc::UnboundedSender<(String, String)>,
) -> TaskResultPayload {
    if security_mode == SecurityMode::PluginOnly {
        let msg = "该探针处于 plugin_only 安全模式，禁止执行任意 Shell 命令".to_string();
        let _ = log_tx.send(("stderr".into(), msg.clone()));
        return TaskResultPayload {
            task_id: task_id.to_string(),
            exit_code: 1,
            error: Some(msg),
            outputs: BTreeMap::new(),
            duration_ms: 0,
        };
    }

    let resolved = resolve_shell_for(
        shell_opt,
        cmd,
        cfg!(windows),
        crate::probe::find_in_path("pwsh").is_some(),
    );
    let prelude = build_env_prelude(env, Some(resolved), cfg!(windows));
    let full_cmd = if prelude.is_empty() { cmd.to_string() } else { format!("{prelude}{cmd}") };
    let mut command = build_shell_command(&full_cmd, Some(resolved));
    command.current_dir(workdir).envs(env.iter()).stdin(Stdio::null());
    if let Some(new_path) = build_child_path(env) {
        command.env("PATH", new_path);
    }
    run_command_streaming(task_id, command, None, secrets, timeout_secs, cancel_rx, log_tx).await
}

pub async fn run_command_streaming(
    task_id: &str,
    mut command: Command,
    stdin_line: Option<String>,
    secrets: &[String],
    timeout_secs: u64,
    cancel_rx: &mut watch::Receiver<bool>,
    log_tx: &mpsc::UnboundedSender<(String, String)>,
) -> TaskResultPayload {
    let t0 = Instant::now();
    command.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    if stdin_line.is_some() {
        command.stdin(Stdio::piped());
    }
    #[cfg(unix)]
    command.process_group(0);

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("启动进程失败: {e}");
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

    #[cfg(windows)]
    let mut win_job = attach_kill_on_close_job(&child);

    if let Some(line) = stdin_line {
        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            let _ = stdin.write_all(line.as_bytes()).await;
            let _ = stdin.write_all(b"\n").await;
            let _ = stdin.shutdown().await;
        }
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (inner_tx, mut inner_rx) = mpsc::unbounded_channel::<(String, String)>();
    let secrets_out = secrets.to_vec();
    let tx_out = inner_tx.clone();
    if let Some(so) = stdout {
        tokio::spawn(async move {
            let mut reader = BufReader::new(so);
            let mut buf = Vec::new();
            while let Ok(n) = reader.read_until(b'\n', &mut buf).await {
                if n == 0 { break; }
                let line = mask_secrets(&decode_line(&buf), &secrets_out);
                buf.clear();
                if tx_out.send(("stdout".into(), line)).is_err() { break; }
            }
        });
    }
    let secrets_err = secrets.to_vec();
    let tx_err = inner_tx.clone();
    if let Some(se) = stderr {
        tokio::spawn(async move {
            let mut reader = BufReader::new(se);
            let mut buf = Vec::new();
            while let Ok(n) = reader.read_until(b'\n', &mut buf).await {
                if n == 0 { break; }
                let line = mask_secrets(&decode_line(&buf), &secrets_err);
                buf.clear();
                if tx_err.send(("stderr".into(), line)).is_err() { break; }
            }
        });
    }
    drop(inner_tx);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let exit_code: Option<i32>;
    let mut err_msg: Option<String> = None;

    loop {
        if *cancel_rx.borrow() {
            #[cfg(windows)]
            kill_process_tree(&mut child, &mut win_job).await;
            #[cfg(not(windows))]
            kill_process_tree(&mut child).await;
            exit_code = Some(-1);
            err_msg = Some("已取消".into());
            break;
        }
        tokio::select! {
            item = inner_rx.recv() => {
                if let Some((st, line)) = item {
                    let _ = log_tx.send((st, line));
                }
            }
            wait = child.wait() => {
                match wait {
                    Ok(st) => exit_code = Some(st.code().unwrap_or(1)),
                    Err(e) => { exit_code = Some(-1); err_msg = Some(format!("等待进程失败: {e}")); }
                }
                break;
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    #[cfg(windows)]
                    kill_process_tree(&mut child, &mut win_job).await;
                    #[cfg(not(windows))]
                    kill_process_tree(&mut child).await;
                    exit_code = Some(-1);
                    err_msg = Some("已取消".into());
                    break;
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                #[cfg(windows)]
                kill_process_tree(&mut child, &mut win_job).await;
                #[cfg(not(windows))]
                kill_process_tree(&mut child).await;
                exit_code = Some(-1);
                err_msg = Some(format!("命令超时（>{timeout_secs}s）"));
                break;
            }
        }
    }

    // Drain remaining buffered lines briefly
    while let Ok(Some((st, line))) = tokio::time::timeout(Duration::from_millis(120), inner_rx.recv()).await {
        let _ = log_tx.send((st, line));
    }

    TaskResultPayload {
        task_id: task_id.to_string(),
        exit_code: exit_code.unwrap_or(1),
        error: err_msg,
        outputs: BTreeMap::new(),
        duration_ms: t0.elapsed().as_millis() as i64,
    }
}
