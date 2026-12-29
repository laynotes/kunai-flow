use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::PathBuf,
};
use tokio::process::Command;

/// 返回可用的 bash 解释器路径。
///
/// Windows 下 `Command::new("bash")` 走 CreateProcess 搜索顺序，会先命中
/// `C:\Windows\System32\bash.exe`（WSL 启动器），而不是 PATH 里的 Git Bash。
/// 如果本机没装 WSL 发行版，它会报：
/// `WSL (xx - Relay) ERROR: CreateProcessCommon:818: execvpe(/bin/bash) failed: No such file or directory`，
/// 导致所有 `bash -lc` 调用（SSH 执行、本地构建、定时脚本等）失败。
/// 因此 Windows 上优先使用 Git for Windows 自带的 bash，可用 `KUNAIFLOW_BASH` 覆盖。
pub fn bash() -> String {
    #[cfg(windows)]
    {
        if let Ok(p) = std::env::var("KUNAIFLOW_BASH") {
            if !p.trim().is_empty() { return p; }
        }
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
        for c in &candidates {
            if std::path::Path::new(c).is_file() { return c.clone(); }
        }
        if let Ok(out) = std::process::Command::new("where").arg("git").output() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(git) = text.lines().map(str::trim).find(|l| !l.is_empty()) {
                if let Some(root) = std::path::Path::new(git).parent().and_then(|p| p.parent()) {
                    let b = root.join("bin").join("bash.exe");
                    if b.is_file() { return b.display().to_string(); }
                }
            }
        }
        "bash".to_string()
    }
    #[cfg(not(windows))]
    {
        "bash".to_string()
    }
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let exts: &[&str] = &[".exe", ".cmd", ".bat", ""];
    #[cfg(not(windows))]
    let exts: &[&str] = &[""];
    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn first_effective_line(cmd: &str) -> &str {
    for line in cmd.lines() {
        let t = line.trim();
        if t.is_empty() { continue; }
        if t.starts_with('#') && !t.starts_with("#!") { continue; }
        return t;
    }
    ""
}

fn first_token_is_ps1(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    let cleaned = first.trim_matches(|c| matches!(c, '"' | '\''));
    cleaned.to_ascii_lowercase().ends_with(".ps1")
}

fn has_posix_indicator(cmd: &str) -> bool {
    let line = first_effective_line(cmd);
    if line.is_empty() { return false; }
    let low = line.to_ascii_lowercase();
    if low.starts_with("#!/bin/bash")
        || low.starts_with("#!/bin/sh")
        || low.starts_with("#!/usr/bin/env bash")
        || low.starts_with("#!/usr/bin/env sh")
    {
        return true;
    }
    for prefix in [
        "bash ", "sh ", "export ", "set -e", "set -u", "set -o ", "set -x",
        "source ", "chmod ", "mkdir -p ", "rm -rf ",
    ] {
        if low.starts_with(prefix) { return true; }
    }
    if line.starts_with("./") {
        let first = line.split_whitespace().next().unwrap_or("").trim_matches(|c| matches!(c, '"' | '\''));
        let fl = first.to_ascii_lowercase();
        if !(fl.ends_with(".ps1") || fl.ends_with(".bat") || fl.ends_with(".cmd")) {
            return true;
        }
    }
    false
}

pub fn resolve_local_shell_for(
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
            if !is_windows {
                if first_token_is_ps1(first_effective_line(cmd)) && has_pwsh {
                    "pwsh"
                } else {
                    "bash"
                }
            } else if has_posix_indicator(cmd) {
                "bash"
            } else if has_pwsh {
                "pwsh"
            } else {
                "powershell"
            }
        }
    }
}

pub fn resolve_local_shell(shell_opt: Option<&str>, cmd: &str) -> &'static str {
    resolve_local_shell_for(shell_opt, cmd, cfg!(windows), find_in_path("pwsh").is_some())
}

pub fn is_windows_shell(resolved_shell: &str) -> bool {
    matches!(resolved_shell, "powershell" | "pwsh" | "cmd")
}

fn to_msys_path(p: &str) -> String {
    let s = p.replace('\\', "/");
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = &s[2..];
        format!("/{drive}{rest}")
    } else {
        s
    }
}

pub fn build_env_prelude(env: &BTreeMap<String, String>, resolved_shell: &str, is_windows: bool) -> String {
    let bin = env.get("KF_TOOLCHAIN_BIN").map(String::as_str).unwrap_or("").trim();
    let jh = env.get("JAVA_HOME").map(String::as_str).unwrap_or("").trim();
    if bin.is_empty() && jh.is_empty() {
        return String::new();
    }
    let sq_posix = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let sq_ps = |s: &str| format!("'{}'", s.replace('\'', "''"));

    match resolved_shell {
        "cmd" => {
            let mut pre = String::new();
            if !bin.is_empty() { pre.push_str(&format!("set \"PATH={bin};%PATH%\" & ")); }
            if !jh.is_empty() { pre.push_str(&format!("set \"JAVA_HOME={jh}\" & ")); }
            pre
        }
        "powershell" | "pwsh" => {
            let sep = if is_windows { ";" } else { ":" };
            let mut pre = String::new();
            if !bin.is_empty() { pre.push_str(&format!("$env:PATH = {} + '{sep}' + $env:PATH; ", sq_ps(bin))); }
            if !jh.is_empty() { pre.push_str(&format!("$env:JAVA_HOME = {}; ", sq_ps(jh))); }
            pre
        }
        _ => {
            let mut pre = String::new();
            if !bin.is_empty() {
                let posix_bin = if is_windows {
                    bin.split(';')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(to_msys_path)
                        .collect::<Vec<_>>()
                        .join(":")
                } else {
                    bin.to_string()
                };
                pre.push_str(&format!("export PATH={}:\"$PATH\"; ", sq_posix(&posix_bin)));
            }
            if !jh.is_empty() {
                let posix_jh = if is_windows { to_msys_path(jh) } else { jh.to_string() };
                pre.push_str(&format!("export JAVA_HOME={}; ", sq_posix(&posix_jh)));
            }
            pre
        }
    }
}

pub fn build_child_path(env: &BTreeMap<String, String>) -> Option<OsString> {
    let extra = env.get("KF_TOOLCHAIN_BIN").filter(|s| !s.is_empty())?;
    let mut dirs: Vec<PathBuf> = std::env::split_paths(extra).collect();
    if let Some(cur) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&cur));
    }
    std::env::join_paths(dirs).ok()
}

pub fn build_command(script: &str, resolved_shell: &str) -> Command {
    match resolved_shell {
        "pwsh" => {
            let mut c = Command::new("pwsh");
            #[cfg(windows)]
            {
                let wrapped = format!(
                    "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); $OutputEncoding = [System.Text.UTF8Encoding]::new(); {script}"
                );
                c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &wrapped]);
            }
            #[cfg(not(windows))]
            {
                c.args(["-NoProfile", "-NonInteractive", "-Command", script]);
            }
            c
        }
        "powershell" => {
            let mut c = Command::new("powershell");
            let wrapped = format!(
                "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); $OutputEncoding = [System.Text.UTF8Encoding]::new(); {script}"
            );
            c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &wrapped]);
            c
        }
        "cmd" => {
            let mut c = Command::new("cmd");
            c.args(["/C", &format!("chcp 65001 >nul & {script}")]);
            c
        }
        "sh" => {
            #[cfg(windows)]
            {
                let mut c = Command::new(bash());
                c.args(["-c", script]);
                c
            }
            #[cfg(not(windows))]
            {
                let mut c = Command::new("sh");
                c.args(["-c", script]);
                c
            }
        }
        _ => {
            let mut c = Command::new(bash());
            c.args(["-lc", script]);
            c
        }
    }
}

/// 解码子进程输出行：优先 UTF-8，失败则按 GBK（Windows 中文 CMD/PowerShell）兜底，去掉末尾换行
pub fn decode_line(bytes: &[u8]) -> String {
    let mut b = bytes;
    while let Some(&last) = b.last() {
        if last == b'\n' || last == b'\r' {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    let (cow, _) = encoding_rs::GBK.decode_without_bom_handling(b);
    cow.into_owned()
}

#[cfg(windows)]
pub struct ProcTreeGuard(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
unsafe impl Send for ProcTreeGuard {}
#[cfg(windows)]
impl Drop for ProcTreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0); }
        }
    }
}

#[cfg(not(windows))]
pub struct ProcTreeGuard;

pub fn configure_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(not(unix))]
    let _ = cmd;
}

#[cfg(windows)]
pub fn attach_process_tree(child: &tokio::process::Child) -> Option<ProcTreeGuard> {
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
        Some(ProcTreeGuard(job))
    }
}

#[cfg(not(windows))]
pub fn attach_process_tree(_child: &tokio::process::Child) -> Option<ProcTreeGuard> {
    None
}

pub async fn kill_process_tree(child: &mut tokio::process::Child, guard: &mut Option<ProcTreeGuard>) {
    #[cfg(unix)]
    {
        let _ = guard;
        if let Some(pid) = child.id() {
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL); }
        }
        let _ = child.start_kill();
    }
    #[cfg(windows)]
    {
        *guard = None;
        let _ = child.start_kill();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = guard;
        let _ = child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_local_shell_explicit_and_auto() {
        assert_eq!(resolve_local_shell_for(Some("powershell"), "echo hi", true, true), "powershell");
        assert_eq!(resolve_local_shell_for(Some("pwsh"), "echo hi", false, false), "pwsh");
        assert_eq!(resolve_local_shell_for(Some("cmd"), "echo hi", true, true), "cmd");
        assert_eq!(resolve_local_shell_for(Some("bash"), ".\\a.ps1", true, true), "bash");

        assert_eq!(resolve_local_shell_for(None, ".\\scripts\\package\\windows.ps1", true, true), "pwsh");
        assert_eq!(resolve_local_shell_for(Some("auto"), ".\\scripts\\package\\windows.ps1", true, false), "powershell");
        assert_eq!(resolve_local_shell_for(None, "cargo build --release", true, false), "powershell");
        assert_eq!(resolve_local_shell_for(None, "./build.sh", true, true), "bash");
        assert_eq!(resolve_local_shell_for(None, "export FOO=1\necho $FOO", true, true), "bash");
        assert_eq!(resolve_local_shell_for(None, "bash deploy.sh", true, true), "bash");
        assert_eq!(resolve_local_shell_for(None, "#!/bin/sh\necho ok", true, true), "bash");

        assert_eq!(resolve_local_shell_for(None, "echo hi", false, true), "bash");
        assert_eq!(resolve_local_shell_for(None, "./script.ps1", false, true), "pwsh");
        assert_eq!(resolve_local_shell_for(None, "./script.ps1", false, false), "bash");
    }

    #[test]
    fn env_prelude_formats_for_powershell_cmd_and_bash() {
        let mut env = BTreeMap::new();
        env.insert("KF_TOOLCHAIN_BIN".into(), "C:\\jdk21\\bin;D:\\mvn\\bin".into());
        env.insert("JAVA_HOME".into(), "C:\\jdk21".into());

        let ps = build_env_prelude(&env, "powershell", true);
        assert!(ps.contains("$env:PATH = 'C:\\jdk21\\bin;D:\\mvn\\bin' + ';' + $env:PATH;"));
        assert!(ps.contains("$env:JAVA_HOME = 'C:\\jdk21';"));

        let cmd = build_env_prelude(&env, "cmd", true);
        assert!(cmd.contains("set \"PATH=C:\\jdk21\\bin;D:\\mvn\\bin;%PATH%\" &"));
        assert!(cmd.contains("set \"JAVA_HOME=C:\\jdk21\" &"));

        let bash_win = build_env_prelude(&env, "bash", true);
        assert!(bash_win.contains("export PATH='/c/jdk21/bin:/d/mvn/bin':\"$PATH\";"));
        assert!(bash_win.contains("export JAVA_HOME='/c/jdk21';"));
    }

    #[test]
    fn decode_line_handles_utf8_and_gbk() {
        assert_eq!(decode_line(b"hello utf8\r\n"), "hello utf8");
        let (gbk_bytes, _, _) = encoding_rs::GBK.encode("构建成功\r\n");
        assert_eq!(decode_line(&gbk_bytes), "构建成功");
    }
}
