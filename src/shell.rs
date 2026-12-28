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
