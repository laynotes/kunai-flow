use kunai_agent_proto::{
    AgentCapabilities, CustomPathProbeSpec, CustomToolProbeSpec, ToolchainReport,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

use crate::{config::AgentConfig, plugin::LoadedPlugin};

pub fn get_hostname() -> String {
    for k in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(v) = std::env::var(k) {
            let t = v.trim();
            if !t.is_empty() { return t.to_string(); }
        }
    }
    if let Ok(out) = std::process::Command::new("hostname").output() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() { return s; }
    }
    "unknown".to_string()
}

fn home_dir() -> PathBuf {
    for k in ["HOME", "USERPROFILE"] {
        if let Ok(v) = std::env::var(k) {
            let t = v.trim();
            if !t.is_empty() { return PathBuf::from(t); }
        }
    }
    PathBuf::from(".")
}

fn expand_home(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        home_dir().join(rest)
    } else if trimmed == "~" {
        home_dir()
    } else {
        PathBuf::from(trimmed)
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

pub fn detect_shells() -> Vec<String> {
    let mut out = Vec::new();
    for s in ["bash", "sh", "pwsh", "powershell", "cmd"] {
        if cfg!(windows) && s == "cmd" {
            out.push("cmd".to_string());
        } else if find_in_path(s).is_some() {
            out.push(s.to_string());
        }
    }
    #[cfg(windows)]
    if !out.iter().any(|s| s == "bash") && crate::exec::find_git_bash_windows().is_some() {
        out.push("bash".to_string());
    }
    out
}

pub fn builtin_bin_name(tool: &str) -> &'static str {
    match tool {
        "java" => "java",
        "node" => "node",
        "maven" => "mvn",
        "rust" => "rustc",
        "go" => "go",
        "dotnet" => "dotnet",
        _ => "",
    }
}

fn builtin_version_args(tool: &str) -> &'static [&'static str] {
    match tool {
        "java" => &["-version"],
        "node" => &["-v"],
        "maven" => &["-version"],
        "rust" => &["--version"],
        "go" => &["version"],
        "dotnet" => &["--version"],
        _ => &["--version"],
    }
}

/// 跨平台解析自定义路径（允许填可执行文件本身或安装根目录）
pub fn resolve_custom_bin(bin: &str, raw_path: &str) -> Option<PathBuf> {
    let raw = raw_path.trim();
    if raw.is_empty() || bin.trim().is_empty() { return None; }
    let base = expand_home(raw);
    if base.is_file() {
        return Some(base);
    }
    #[cfg(windows)]
    let exts: &[&str] = if bin.contains('.') { &[""] } else { &[".exe", ".cmd", ".bat", ""] };
    #[cfg(not(windows))]
    let exts: &[&str] = &[""];

    for sub in ["", "bin", "Contents/Home/bin", "Home/bin"] {
        let dir = if sub.is_empty() { base.clone() } else { base.join(sub) };
        for ext in exts {
            let c = dir.join(format!("{bin}{ext}"));
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

fn push_glob(out: &mut Vec<PathBuf>, pat: &str) {
    let expanded = if let Some(rest) = pat.strip_prefix("~/") {
        home_dir().join(rest).display().to_string()
    } else {
        pat.to_string()
    };
    if let Ok(it) = glob::glob(&expanded) {
        for p in it.flatten() {
            if p.is_file() {
                out.push(p);
            }
        }
    }
}

fn candidate_bins(tool: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(not(windows))]
    let pats: &[&str] = match tool {
        "java" => &[
            "~/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java",
            "~/Library/Java/JavaVirtualMachines/*/bin/java",
            "/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java",
            "/Library/Java/JavaVirtualMachines/*/bin/java",
            "~/.sdkman/candidates/java/*/bin/java",
            "/usr/lib/jvm/*/bin/java",
            "/opt/*jdk*/bin/java",
            "/opt/*/jdk*/bin/java",
        ],
        "node" => &[
            "~/.nvm/versions/node/*/bin/node",
            "~/.fnm/node-versions/*/installation/bin/node",
            "~/.volta/tools/image/node/*/bin/node",
            "/usr/local/n/versions/node/*/bin/node",
            "/opt/homebrew/opt/node*/bin/node",
            "/usr/local/opt/node*/bin/node",
        ],
        "maven" => &[
            "~/.sdkman/candidates/maven/*/bin/mvn",
            "~/apps/apache-maven-*/bin/mvn",
            "/opt/apache-maven-*/bin/mvn",
            "/usr/share/maven/bin/mvn",
            "/opt/homebrew/opt/maven/bin/mvn",
            "/usr/local/opt/maven/bin/mvn",
        ],
        "rust" => &["~/.rustup/toolchains/*/bin/rustc", "~/.cargo/bin/rustc"],
        "go" => &[
            "/usr/local/go/bin/go",
            "/usr/local/go*/bin/go",
            "~/sdk/go*/bin/go",
            "/opt/homebrew/opt/go/bin/go",
        ],
        _ => &[],
    };
    #[cfg(windows)]
    let mut pats_owned: Vec<String> = Vec::new();
    #[cfg(windows)]
    {
        let appdata = std::env::var("APPDATA").unwrap_or_default();
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
        match tool {
            "java" => {
                pats_owned.push(format!("{pf}\\Java\\*\\bin\\java.exe"));
                pats_owned.push(format!("{pf}\\Eclipse Adoptium\\*\\bin\\java.exe"));
                pats_owned.push(format!("{pf}\\Zulu\\*\\bin\\java.exe"));
                pats_owned.push(format!("{pf}\\Microsoft\\jdk-*\\bin\\java.exe"));
            }
            "node" => {
                pats_owned.push(format!("{pf}\\nodejs\\node.exe"));
                if !appdata.is_empty() {
                    pats_owned.push(format!("{appdata}\\nvm\\*\\node.exe"));
                }
            }
            "maven" => {
                pats_owned.push(format!("{pf}\\Apache\\maven*\\bin\\mvn.cmd"));
                pats_owned.push("C:\\apache-maven-*\\bin\\mvn.cmd".into());
            }
            "rust" => {
                pats_owned.push("~/.rustup/toolchains/*/bin/rustc.exe".into());
                pats_owned.push("~/.cargo/bin/rustc.exe".into());
            }
            "go" => {
                pats_owned.push(format!("{pf}\\Go\\bin\\go.exe"));
                pats_owned.push("C:\\Go\\bin\\go.exe".into());
            }
            _ => {}
        }
    }
    #[cfg(not(windows))]
    for pat in pats {
        push_glob(&mut out, pat);
    }
    #[cfg(windows)]
    for pat in &pats_owned {
        push_glob(&mut out, pat);
    }
    out.sort();
    out
}

/// 版本归一化，与控制面 `src/toolchain.rs::version_from_raw` 保持一致
pub fn version_from_raw(tool: &str, first: &str) -> Option<String> {
    match tool {
        "java" => {
            let q = first.split('"').nth(1)?;
            if let Some(r) = q.strip_prefix("1.") {
                r.split('.').next().map(|s| s.to_string())
            } else {
                q.split('.').next().map(|s| s.to_string())
            }
        }
        "node" => first.trim_start_matches('v').split('.').next().map(|s| s.to_string()),
        "maven" => {
            let mut it = first.split_whitespace();
            let mut ver = String::new();
            while let Some(w) = it.next() {
                if w == "Maven" {
                    if let Some(v) = it.next() {
                        ver = v.split('.').take(2).collect::<Vec<_>>().join(".");
                    }
                    break;
                }
            }
            if ver.is_empty() { None } else { Some(ver) }
        }
        "rust" => first.strip_prefix("rustc ").unwrap_or(first).split_whitespace().next().map(|s| s.to_string()),
        "go" => first.split_whitespace().find_map(|t| {
            t.strip_prefix("go")
                .filter(|v| v.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false))
                .map(|v| v.to_string())
        }),
        _ => extract_version_token(first),
    }
}

pub fn extract_version_token(line: &str) -> Option<String> {
    for tok in line.split_whitespace() {
        let Some(i) = tok.find(|c: char| c.is_ascii_digit()) else { continue };
        let mut out = String::new();
        for ch in tok[i..].chars() {
            if ch.is_ascii_digit() || ch == '.' { out.push(ch); } else { break; }
        }
        let out = out.trim_matches('.').to_string();
        if !out.is_empty() { return Some(out); }
    }
    None
}

async fn run_probe_cmd(
    bin: &Path,
    args: &[&str],
    extra_java_home: Option<&str>,
) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if let Some(jh) = extra_java_home {
        if std::env::var_os("JAVA_HOME").map(|v| v.is_empty()).unwrap_or(true) {
            cmd.env("JAVA_HOME", jh);
        }
    }
    let out = tokio::time::timeout(Duration::from_secs(6), cmd.output()).await.ok()?.ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let line = combined.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.to_string())
}

fn jdk_home_from_java_bin(java_bin: &Path) -> Option<String> {
    let bin_dir = java_bin.parent()?;
    let home = bin_dir.parent()?;
    Some(home.display().to_string())
}

async fn probe_builtin_bin(bin: &Path, tool: &str, fallback_java_home: Option<&str>) -> Option<(String, String)> {
    let raw = run_probe_cmd(
        bin,
        builtin_version_args(tool),
        if tool == "maven" { fallback_java_home } else { None },
    ).await?;
    let version = version_from_raw(tool, &raw)?;
    Some((version, raw))
}

async fn probe_custom_bin(bin: &Path, version_args: &str, tool: &str, fallback_java_home: Option<&str>) -> Option<(String, String)> {
    let args_owned: Vec<String> = if version_args.trim().is_empty() {
        builtin_version_args(tool).iter().map(|s| s.to_string()).collect()
    } else {
        version_args.split_whitespace().map(|s| s.to_string()).collect()
    };
    let arg_refs: Vec<&str> = args_owned.iter().map(String::as_str).collect();
    let raw = run_probe_cmd(
        bin,
        &arg_refs,
        if tool == "maven" { fallback_java_home } else { None },
    ).await?;
    let version = if ["java", "node", "maven", "rust", "go"].contains(&tool) {
        version_from_raw(tool, &raw).or_else(|| extract_version_token(&raw))?
    } else {
        extract_version_token(&raw)?
    };
    Some((version, raw))
}

pub async fn detect_toolchains(
    cfg: &AgentConfig,
    custom_types: &[CustomToolProbeSpec],
    custom_paths: &[CustomPathProbeSpec],
) -> Vec<ToolchainReport> {
    let mut out: Vec<ToolchainReport> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut detected_java_home: Option<String> = None;

    for tool in ["java", "node", "maven", "rust", "go", "dotnet"] {
        let mut bins: Vec<(PathBuf, bool)> = Vec::new();
        if let Some(b) = find_in_path(builtin_bin_name(tool)) {
            bins.push((b, true));
        }
        for b in candidate_bins(tool) {
            if !bins.iter().any(|(existing, _)| existing == &b) {
                bins.push((b, false));
            }
        }
        for (b, is_default) in bins {
            if let Some((version, raw)) = probe_builtin_bin(&b, tool, detected_java_home.as_deref()).await {
                if tool == "java" && detected_java_home.is_none() {
                    detected_java_home = jdk_home_from_java_bin(&b);
                }
                if !seen.insert(format!("{tool}:{version}")) {
                    continue;
                }
                out.push(ToolchainReport {
                    tool: tool.to_string(),
                    version,
                    path: b.display().to_string(),
                    raw,
                    source: "auto".to_string(),
                    default: is_default,
                    id: None,
                });
            }
        }
    }

    // 控制面下发的自定义插件类型（如 python / gradle / pnpm）
    for ct in custom_types {
        if let Some(b) = find_in_path(&ct.bin) {
            if let Some((version, raw)) = probe_custom_bin(&b, &ct.version_args, &ct.tool, detected_java_home.as_deref()).await {
                if seen.insert(format!("{}:{version}", ct.tool)) {
                    out.push(ToolchainReport {
                        tool: ct.tool.clone(),
                        version,
                        path: b.display().to_string(),
                        raw,
                        source: "auto".to_string(),
                        default: true,
                        id: None,
                    });
                }
            }
        }
    }

    // 本地 agent.toml 声明的固定路径（总是保留，不按版本去重）
    for entry in &cfg.toolchains {
        let tool = entry.tool.trim();
        if tool.is_empty() || entry.path.trim().is_empty() { continue; }
        let (bin_name, ver_args) = if let Some(ct) = custom_types.iter().find(|c| c.tool == tool) {
            (ct.bin.as_str(), ct.version_args.as_str())
        } else {
            (builtin_bin_name(tool), "")
        };
        let resolved = resolve_custom_bin(bin_name, &entry.path);
        let probed = match &resolved {
            Some(b) => probe_custom_bin(b, ver_args, tool, detected_java_home.as_deref()).await,
            None => None,
        };
        match (resolved, probed) {
            (Some(b), Some((version, raw))) => out.push(ToolchainReport {
                tool: tool.to_string(),
                version,
                path: b.display().to_string(),
                raw,
                source: "custom".to_string(),
                default: false,
                id: None,
            }),
            _ => out.push(ToolchainReport {
                tool: tool.to_string(),
                version: "?".to_string(),
                path: entry.path.clone(),
                raw: "路径不可用".to_string(),
                source: "custom".to_string(),
                default: false,
                id: None,
            }),
        }
    }

    // 控制面下发的自定义路径（带数据库 ID，方便前端校验/展示/删除）
    for cp in custom_paths {
        let bin = resolve_custom_bin(&cp.bin, &cp.path);
        let probed = match &bin {
            Some(b) => probe_custom_bin(b, &cp.version_args, &cp.tool, detected_java_home.as_deref()).await,
            None => None,
        };
        match (bin, probed) {
            (Some(b), Some((version, raw))) => out.push(ToolchainReport {
                tool: cp.tool.clone(),
                version,
                path: b.display().to_string(),
                raw,
                source: "custom".to_string(),
                default: false,
                id: Some(cp.id.clone()),
            }),
            _ => out.push(ToolchainReport {
                tool: cp.tool.clone(),
                version: "?".to_string(),
                path: cp.path.clone(),
                raw: "路径不可用".to_string(),
                source: "custom".to_string(),
                default: false,
                id: Some(cp.id.clone()),
            }),
        }
    }

    out
}

pub async fn probe_capabilities(
    cfg: &AgentConfig,
    plugins: &[LoadedPlugin],
    custom_types: &[CustomToolProbeSpec],
    custom_paths: &[CustomPathProbeSpec],
) -> AgentCapabilities {
    let toolchains = detect_toolchains(cfg, custom_types, custom_paths).await;
    AgentCapabilities {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        hostname: get_hostname(),
        agent_version: env!("CARGO_PKG_VERSION").to_string(),
        security_mode: cfg.security_mode,
        max_concurrency: cfg.max_concurrency,
        shells: detect_shells(),
        labels: cfg.labels.clone(),
        toolchains,
        plugins: plugins.iter().map(|p| p.spec.clone()).collect(),
    }
}
