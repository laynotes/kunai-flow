use std::{collections::HashSet, path::{Path, PathBuf}, sync::Arc, time::{Duration, Instant}};
use tokio::process::Command;

use crate::{db, state::AppState};

pub const TOOLS: [&str; 5] = ["java", "node", "maven", "rust", "go"];

#[derive(Debug, Clone, serde::Serialize)]
pub struct Install {
    pub tool: String,
    pub version: String,
    pub raw: String,
    pub path: String,
    pub source: String,
    pub default: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CustomType {
    pub id: String,
    pub key: String,
    pub label: String,
    pub bin: String,
    pub version_args: String,
}

pub async fn load_custom_types(state: &Arc<AppState>, tenant_id: &str) -> Vec<CustomType> {
    let rows = sqlx::query("SELECT id, key, label, bin, version_args FROM toolchain_type WHERE tenant_id = $1 ORDER BY created_at")
        .bind(tenant_id).fetch_all(&state.db).await.unwrap_or_default();
    rows.iter().map(|r| CustomType {
        id: db::col_str(r, "id"), key: db::col_str(r, "key"), label: db::col_str(r, "label"),
        bin: db::col_str(r, "bin"), version_args: db::col_str(r, "version_args"),
    }).collect()
}

fn home() -> PathBuf {
    for k in ["HOME", "USERPROFILE"] {
        if let Ok(v) = std::env::var(k) {
            let t = v.trim();
            if !t.is_empty() { return PathBuf::from(t); }
        }
    }
    PathBuf::from(".")
}

pub fn bin_name(tool: &str) -> &'static str {
    match tool { "java" => "java", "node" => "node", "maven" => "mvn", "rust" => "rustc", "go" => "go", _ => "" }
}

fn expand_home(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        home().join(rest)
    } else if trimmed == "~" {
        home()
    } else {
        PathBuf::from(trimmed)
    }
}

fn push_glob(out: &mut Vec<PathBuf>, pat: &str) {
    let expanded = if let Some(rest) = pat.strip_prefix("~/").or_else(|| pat.strip_prefix("~\\")) {
        home().join(rest).display().to_string()
    } else {
        pat.to_string()
    };
    if let Ok(it) = glob::glob(&expanded) {
        for p in it.flatten() {
            if p.is_file() { out.push(p); }
        }
    }
}

fn candidate_bins(tool: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(not(windows))]
    {
        let pats: &[&str] = match tool {
            "java" => &[
                "~/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java",
                "~/Library/Java/JavaVirtualMachines/*/bin/java",
                "/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java",
                "/Library/Java/JavaVirtualMachines/*/bin/java",
                "~/.sdkman/candidates/java/*/bin/java",
                "/usr/lib/jvm/*/bin/java",
                "~/opt/*jdk*/bin/java",
                "~/opt/*/jdk*/bin/java",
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
            "go" => &["/usr/local/go/bin/go", "/usr/local/go*/bin/go", "~/sdk/go*/bin/go", "/opt/homebrew/opt/go/bin/go"],
            _ => &[],
        };
        for pat in pats { push_glob(&mut out, pat); }
    }
    #[cfg(windows)]
    {
        let mut pats: Vec<String> = Vec::new();
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
        let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_default();
        let localapp = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let appdata = std::env::var("APPDATA").unwrap_or_default();
        match tool {
            "java" => {
                for base in [&pf, &pf86].into_iter().filter(|s| !s.is_empty()) {
                    pats.push(format!("{base}\\Java\\*\\bin\\java.exe"));
                    pats.push(format!("{base}\\Eclipse Adoptium\\*\\bin\\java.exe"));
                    pats.push(format!("{base}\\Zulu\\*\\bin\\java.exe"));
                    pats.push(format!("{base}\\Microsoft\\jdk-*\\bin\\java.exe"));
                }
                pats.push("~/.jdks/*/bin/java.exe".into());
            }
            "node" => {
                pats.push(format!("{pf}\\nodejs\\node.exe"));
                if !appdata.is_empty() { pats.push(format!("{appdata}\\nvm\\*\\node.exe")); }
                if !localapp.is_empty() {
                    pats.push(format!("{localapp}\\Programs\\nodejs\\node.exe"));
                    pats.push(format!("{localapp}\\fnm_multishells\\*\\node.exe"));
                }
            }
            "maven" => {
                pats.push(format!("{pf}\\Apache\\maven*\\bin\\mvn.cmd"));
                pats.push("C:\\apache-maven-*\\bin\\mvn.cmd".into());
                pats.push("~/opt/*maven*/bin/mvn.cmd".into());
            }
            "rust" => {
                pats.push("~/.rustup/toolchains/*/bin/rustc.exe".into());
                pats.push("~/.cargo/bin/rustc.exe".into());
            }
            "go" => {
                pats.push(format!("{pf}\\Go\\bin\\go.exe"));
                pats.push("C:\\Go\\bin\\go.exe".into());
            }
            _ => {}
        }
        for pat in &pats { push_glob(&mut out, pat); }
    }
    out.sort();
    out
}

fn which(bin: &str) -> Option<PathBuf> {
    crate::shell::find_in_path(bin)
}

/// 用户填的可以是可执行文件本身，也可以是安装目录
pub fn resolve_custom_bin(bin: &str, raw_path: &str) -> Option<PathBuf> {
    let raw = raw_path.trim();
    if raw.is_empty() || bin.trim().is_empty() { return None; }
    let p = expand_home(raw);
    if p.is_file() { return Some(p); }
    #[cfg(windows)]
    let exts: &[&str] = if bin.contains('.') { &[""] } else { &[".exe", ".cmd", ".bat", ""] };
    #[cfg(not(windows))]
    let exts: &[&str] = &[""];
    for sub in ["", "bin", "Contents/Home/bin", "Home/bin"] {
        let dir = if sub.is_empty() { p.clone() } else { p.join(sub) };
        for ext in exts {
            let c = dir.join(format!("{bin}{ext}"));
            if c.is_file() { return Some(c); }
        }
    }
    None
}

pub fn resolve_custom(tool: &str, raw_path: &str) -> Option<PathBuf> {
    resolve_custom_bin(bin_name(tool), raw_path)
}

async fn run_probe_cmd_with_java(
    bin: &Path,
    args: &[&str],
    fallback_java_home: Option<&str>,
) -> Option<(bool, String)> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    let env_jh_valid = std::env::var_os("JAVA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .map(|p| p.join("bin").is_dir())
        .unwrap_or(false);
    if !env_jh_valid {
        if let Some(jh) = fallback_java_home.filter(|s| !s.trim().is_empty()) {
            cmd.env("JAVA_HOME", jh);
            let mut dirs: Vec<PathBuf> = vec![Path::new(jh).join("bin")];
            if let Some(cur) = std::env::var_os("PATH") {
                dirs.extend(std::env::split_paths(&cur));
            }
            if let Ok(joined) = std::env::join_paths(dirs) {
                cmd.env("PATH", joined);
            }
        }
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(6), cmd.output()).await.ok()?.ok()?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Some((out.status.success(), text))
}

pub async fn probe_bin_with_java(
    bin: &Path,
    tool: &str,
    fallback_java_home: Option<&str>,
) -> Option<(String, String)> {
    let args: &[&str] = match tool {
        "java" => &["-version"],
        "node" => &["-v"],
        "maven" => &["-version"],
        "rust" => &["--version"],
        "go" => &["version"],
        _ => return None,
    };
    let (_ok, text) = run_probe_cmd_with_java(
        bin,
        args,
        if tool == "maven" { fallback_java_home } else { None },
    ).await?;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(version) = version_from_raw(tool, line) {
            return Some((version, line.to_string()));
        }
    }
    None
}

pub fn version_from_raw(tool: &str, first: &str) -> Option<String> {
    match tool {
        "java" => {
            let q = first.split('"').nth(1)?;
            if let Some(r) = q.strip_prefix("1.") { r.split('.').next().map(|s| s.to_string()) } else { q.split('.').next().map(|s| s.to_string()) }
        }
        "node" => first.trim_start_matches('v').split('.').next().map(|s| s.to_string()),
        "maven" => {
            let mut it = first.split_whitespace();
            let mut ver = String::new();
            while let Some(w) = it.next() {
                if w == "Maven" { if let Some(v) = it.next() { ver = v.split('.').take(2).collect::<Vec<_>>().join("."); } break; }
            }
            if ver.is_empty() { None } else { Some(ver) }
        }
        "rust" => first.strip_prefix("rustc ").unwrap_or(first).split_whitespace().next().map(|s| s.to_string()),
        "go" => first.split_whitespace().find_map(|t| t.strip_prefix("go").filter(|v| v.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)).map(|v| v.to_string())),
        _ => None,
    }
}

pub fn extract_version_token(line: &str) -> Option<String> {
    for tok in line.split_whitespace() {
        let Some(i) = tok.find(|c: char| c.is_ascii_digit()) else { continue };
        let mut out = String::new();
        for ch in tok[i..].chars() {
            if ch.is_ascii_digit() || ch == '.' { out.push(ch) } else { break }
        }
        let out = out.trim_matches('.').to_string();
        if !out.is_empty() { return Some(out); }
    }
    None
}

pub async fn probe_custom_bin_with_java(
    bin: &Path,
    version_args: &str,
    fallback_java_home: Option<&str>,
) -> Option<(String, String)> {
    let args_owned: Vec<String> = if version_args.trim().is_empty() {
        vec!["--version".to_string()]
    } else {
        version_args.split_whitespace().map(|s| s.to_string()).collect()
    };
    let arg_refs: Vec<&str> = args_owned.iter().map(String::as_str).collect();
    let (ok, text) = run_probe_cmd_with_java(bin, &arg_refs, fallback_java_home).await?;
    if !ok { return None; }
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(version) = extract_version_token(line) {
            return Some((version, line.to_string()));
        }
    }
    None
}

#[allow(dead_code)]
pub async fn probe_custom_bin(bin: &Path, version_args: &str) -> Option<(String, String)> {
    probe_custom_bin_with_java(bin, version_args, None).await
}

fn jdk_home_from_java_bin(java_bin: &Path) -> Option<String> {
    Some(java_bin.parent()?.parent()?.display().to_string())
}

pub async fn detect_local_java_home(state: &Arc<AppState>, tenant_id: &str) -> Option<String> {
    if let Some(b) = which("java") {
        if let Some(h) = jdk_home_from_java_bin(&b) { return Some(h); }
    }
    for b in candidate_bins("java") {
        if let Some(h) = jdk_home_from_java_bin(&b) { return Some(h); }
    }
    let rows = sqlx::query("SELECT path FROM toolchain_install WHERE tenant_id = $1 AND (tool = 'java' OR tool = 'jdk') AND server_id = '' ORDER BY created_at")
        .bind(tenant_id).fetch_all(&state.db).await.unwrap_or_default();
    for r in rows {
        let p = db::col_str(&r, "path");
        if let Some(b) = resolve_custom("java", &p) {
            if let Some(h) = jdk_home_from_java_bin(&b) { return Some(h); }
        }
    }
    None
}

pub fn version_matches(tool: &str, want: &str, got: &str) -> bool {
    match tool {
        "java" | "node" => got == want,
        "maven" => got == want || (want == "3.9" && got == "3.8"),
        "rust" => want == "stable" || got == want || got.starts_with(&format!("{want}.")),
        _ => got == want || got.starts_with(&format!("{want}.")),
    }
}

const LOCAL_TC_CACHE_TTL: Duration = Duration::from_secs(60);

pub async fn invalidate_local_cache(state: &Arc<AppState>, tenant_id: &str) {
    state.local_tc_cache.write().await.remove(tenant_id);
}

pub async fn detect_installs_cached(
    state: &Arc<AppState>,
    tenant_id: &str,
    force_refresh: bool,
) -> Vec<Install> {
    if !force_refresh {
        if let Some((ts, cached)) = state.local_tc_cache.read().await.get(tenant_id) {
            if ts.elapsed() < LOCAL_TC_CACHE_TTL {
                return cached.clone();
            }
        }
    }
    let list = detect_installs(state, tenant_id).await;
    state.local_tc_cache.write().await.insert(tenant_id.to_string(), (Instant::now(), list.clone()));
    list
}

async fn probe_candidates_parallel(
    bins: Vec<(PathBuf, bool)>,
    tool: &str,
    fallback_java_home: Option<&str>,
) -> Vec<(PathBuf, bool, Option<(String, String)>)> {
    let tool_owned = tool.to_string();
    let jh_owned = fallback_java_home.map(|s| s.to_string());
    let mut handles = Vec::with_capacity(bins.len());
    for (b, is_default) in bins {
        let t = tool_owned.clone();
        let jh = jh_owned.clone();
        handles.push(tokio::spawn(async move {
            let res = probe_bin_with_java(&b, &t, jh.as_deref()).await;
            (b, is_default, res)
        }));
    }
    let mut out = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(item) = h.await {
            out.push(item);
        }
    }
    out
}

pub async fn detect_installs(state: &Arc<AppState>, tenant_id: &str) -> Vec<Install> {
    let mut out: Vec<Install> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut fallback_java_home: Option<String> = None;
    for tool in TOOLS {
        let mut bins: Vec<(PathBuf, bool)> = Vec::new();
        if let Some(b) = which(bin_name(tool)) { bins.push((b, true)); }
        for b in candidate_bins(tool) {
            if b.is_file() && !bins.iter().any(|(x, _)| x == &b) { bins.push((b, false)); }
        }
        for (b, is_default, probed) in probe_candidates_parallel(bins, tool, fallback_java_home.as_deref()).await {
            if let Some((version, raw)) = probed {
                if tool == "java" && fallback_java_home.is_none() {
                    fallback_java_home = jdk_home_from_java_bin(&b);
                }
                if !seen.insert(format!("{}:{}", tool, version)) { continue; }
                out.push(Install { tool: tool.into(), version, raw, path: b.display().to_string(), source: "auto".into(), default: is_default, id: None });
            }
        }
        if tool == "java" && fallback_java_home.is_none() {
            fallback_java_home = detect_local_java_home(state, tenant_id).await;
        }
        let rows = sqlx::query("SELECT id, path FROM toolchain_install WHERE tenant_id = $1 AND tool = $2 AND server_id = '' ORDER BY created_at")
            .bind(tenant_id).bind(tool).fetch_all(&state.db).await.unwrap_or_default();
        for r in rows {
            let id = db::col_str(&r, "id");
            let p = db::col_str(&r, "path");
            let bin = resolve_custom(tool, &p);
            let probed = match &bin { Some(b) => probe_bin_with_java(b, tool, fallback_java_home.as_deref()).await, None => None };
            match (bin, probed) {
                (Some(b), Some((version, raw))) => {
                    if tool == "java" && fallback_java_home.is_none() {
                        fallback_java_home = jdk_home_from_java_bin(&b);
                    }
                    out.push(Install { tool: tool.into(), version, raw, path: b.display().to_string(), source: "custom".into(), default: false, id: Some(id) });
                }
                _ => out.push(Install { tool: tool.into(), version: "?".into(), raw: "路径不可用".into(), path: p, source: "custom".into(), default: false, id: Some(id) }),
            }
        }
    }
    for ct in load_custom_types(state, tenant_id).await {
        let mut bins: Vec<(PathBuf, bool)> = Vec::new();
        if let Some(b) = which(&ct.bin) { bins.push((b, true)); }
        for (b, is_default) in bins {
            if let Some((version, raw)) = probe_custom_bin_with_java(&b, &ct.version_args, fallback_java_home.as_deref()).await {
                if !seen.insert(format!("{}:{}", ct.key, version)) { continue; }
                out.push(Install { tool: ct.key.clone(), version, raw, path: b.display().to_string(), source: "auto".into(), default: is_default, id: None });
            }
        }
        let rows = sqlx::query("SELECT id, path FROM toolchain_install WHERE tenant_id = $1 AND tool = $2 AND server_id = '' ORDER BY created_at")
            .bind(tenant_id).bind(&ct.key).fetch_all(&state.db).await.unwrap_or_default();
        for r in rows {
            let id = db::col_str(&r, "id");
            let p = db::col_str(&r, "path");
            let bin = resolve_custom_bin(&ct.bin, &p);
            let probed = match &bin { Some(b) => probe_custom_bin_with_java(b, &ct.version_args, fallback_java_home.as_deref()).await, None => None };
            match (bin, probed) {
                (Some(b), Some((version, raw))) => out.push(Install { tool: ct.key.clone(), version, raw, path: b.display().to_string(), source: "custom".into(), default: false, id: Some(id) }),
                _ => out.push(Install { tool: ct.key.clone(), version: "?".into(), raw: "路径不可用".into(), path: p, source: "custom".into(), default: false, id: Some(id) }),
            }
        }
    }
    out
}


/// 通过 SSH 在已添加的服务器上探测工具链版本（内置工具 + 自定义插件类型）
pub async fn detect_remote_installs(state: &Arc<AppState>, tenant_id: &str, server_id: &str) -> Result<Vec<Install>, String> {
    let custom_types = load_custom_types(state, tenant_id).await;
    let mut script = String::from(
"probe() {
 tool=\"$1\"; shift
 for p in \"$@\"; do
  [ -x \"$p\" ] || continue
  case \"$tool\" in
   java) v=$(\"$p\" -version 2>&1 | head -n 1);;
   node) v=$(\"$p\" -v 2>&1 | head -n 1);;
   maven) v=$(\"$p\" -version 2>&1 | head -n 1);;
   rust) v=$(\"$p\" --version 2>&1 | head -n 1);;
   go) v=$(\"$p\" version 2>&1 | head -n 1);;
  esac
  printf 'CAND|%s|%s|%s\\n' \"$tool\" \"$p\" \"$v\"
 done
}
if [ -z \"$JAVA_HOME\" ]; then for jc in \"$(command -v java 2>/dev/null || true)\" $HOME/opt/jdk*/bin/java $HOME/.sdkman/candidates/java/*/bin/java /usr/lib/jvm/*/bin/java /opt/*jdk*/bin/java /opt/*/jdk*/bin/java; do if [ -f \"$jc\" ] && [ -x \"$jc\" ]; then JAVA_HOME=$(cd \"$(dirname \"$jc\")/..\" 2>/dev/null && pwd); export JAVA_HOME; break; fi; done; fi
probe java /usr/lib/jvm/*/bin/java $HOME/.sdkman/candidates/java/*/bin/java /opt/*jdk*/bin/java /opt/*/jdk*/bin/java
j=$(command -v java 2>/dev/null || true); [ -n \"$j\" ] && probe java \"$j\"
probe node $HOME/.nvm/versions/node/*/bin/node /usr/local/n/versions/node/*/bin/node /opt/node*/bin/node /usr/local/bin/node
j=$(command -v node 2>/dev/null || true); [ -n \"$j\" ] && probe node \"$j\"
probe maven $HOME/.sdkman/candidates/maven/*/bin/mvn /opt/apache-maven-*/bin/mvn /usr/share/maven/bin/mvn /usr/local/bin/mvn
j=$(command -v mvn 2>/dev/null || true); [ -n \"$j\" ] && probe maven \"$j\"
probe rust $HOME/.rustup/toolchains/*/bin/rustc $HOME/.cargo/bin/rustc /usr/bin/rustc
j=$(command -v rustc 2>/dev/null || true); [ -n \"$j\" ] && probe rust \"$j\"
probe go /usr/local/go/bin/go /usr/local/go*/bin/go $HOME/sdk/go*/bin/go /usr/bin/go
j=$(command -v go 2>/dev/null || true); [ -n \"$j\" ] && probe go \"$j\"
");
    for ct in &custom_types {
        let bin = crate::ssh::quote(&ct.bin);
        let args = ct.version_args.split_whitespace().map(|a| crate::ssh::quote(a)).collect::<Vec<_>>().join(" ");
        script.push_str(&format!("c=$(command -v {bin} 2>/dev/null || true); if [ -n \"$c\" ]; then v=$(\"$c\" {args} 2>&1 | head -n 1); printf 'CAND|%s|%s|%s\\n' {} \"$c\" \"$v\"; fi\n", crate::ssh::quote(&ct.key)));
    }
    // 服务器上的自定义路径（toolchain_install.server_id = 该服务器）：可填可执行文件本身或安装目录
    let custom_rows = sqlx::query("SELECT id, tool, path FROM toolchain_install WHERE tenant_id = $1 AND server_id = $2 ORDER BY created_at")
        .bind(tenant_id).bind(server_id).fetch_all(&state.db).await.unwrap_or_default();
    // 若远端 JAVA_HOME 仍为空，先从自定义 Java 路径推导，避免自定义 Maven 探测时报 JAVA_HOME 未定义
    for r in &custom_rows {
        let tool = db::col_str(r, "tool");
        if tool != "java" && tool != "jdk" { continue; }
        let path = db::col_str(r, "path").trim().to_string();
        if path.is_empty() { continue; }
        let root = path.trim_end_matches('/').to_string();
        let cands = [path.clone(), format!("{root}/java"), format!("{root}/bin/java")];
        let words = cands.iter().map(|c| crate::ssh::quote(c)).collect::<Vec<_>>().join(" ");
        script.push_str(&format!(
            "if [ -z \"$JAVA_HOME\" ]; then for p in {words}; do if [ -f \"$p\" ] && [ -x \"$p\" ]; then JAVA_HOME=$(cd \"$(dirname \"$p\")/..\" 2>/dev/null && pwd); export JAVA_HOME; export PATH=\"$JAVA_HOME/bin:$PATH\"; break; fi; done; fi\n"
        ));
    }
    for r in custom_rows {
        let id = db::col_str(&r, "id");
        let tool = db::col_str(&r, "tool");
        let path = db::col_str(&r, "path").trim().to_string();
        if path.is_empty() { continue; }
        let (bin, ver_args) = if TOOLS.contains(&tool.as_str()) {
            let a = match tool.as_str() { "java" | "maven" => "-version", "node" => "-v", "rust" => "--version", "go" => "version", _ => "--version" };
            (bin_name(&tool).to_string(), a.to_string())
        } else if let Some(ct) = custom_types.iter().find(|c| c.key == tool) {
            (ct.bin.clone(), if ct.version_args.trim().is_empty() { "--version".to_string() } else { ct.version_args.clone() })
        } else { continue };
        let args = ver_args.split_whitespace().map(|a| crate::ssh::quote(a)).collect::<Vec<_>>().join(" ");
        let root = path.trim_end_matches('/').to_string();
        let cands = [path.clone(), format!("{root}/{bin}"), format!("{root}/bin/{bin}")];
        let words = cands.iter().map(|c| crate::ssh::quote(c)).collect::<Vec<_>>().join(" ");
        script.push_str(&format!(
            "for p in {words}; do if [ -f \"$p\" ] && [ -x \"$p\" ]; then v=$(\"$p\" {args} 2>&1 | head -n 1); printf 'CCAND|%s|%s|%s|%s\\n' {} {} \"$p\" \"$v\"; break; fi; done\n",
            crate::ssh::quote(&id), crate::ssh::quote(&tool)
        ));
    }
    let (code, out) = crate::ssh::exec_output(state, tenant_id, server_id, &script, 60).await?;
    if code != 0 && out.trim().is_empty() { return Err(format!("服务器探测失败: {}", out.chars().take(300).collect::<String>())); }
    let mut list = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for line in out.lines() {
        let Some(rest) = line.trim().strip_prefix("CAND|") else { continue };
        let mut parts = rest.splitn(3, '|');
        let (Some(tool), Some(path), Some(raw)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let raw = raw.trim();
        if raw.is_empty() { continue; }
        let Some(version) = version_from_raw(tool, raw).or_else(|| extract_version_token(raw)) else { continue };
        if !seen.insert(format!("{}:{}", tool, version)) { continue; }
        list.push(Install { tool: tool.to_string(), version, raw: raw.to_string(), path: path.to_string(), source: "auto".into(), default: false, id: None });
    }
    for line in out.lines() {
        let Some(rest) = line.trim().strip_prefix("CCAND|") else { continue };
        let mut parts = rest.splitn(4, '|');
        let (Some(id), Some(tool), Some(path), Some(raw)) = (parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
        let raw = raw.trim();
        if raw.is_empty() { continue; }
        let Some(version) = version_from_raw(tool, raw).or_else(|| extract_version_token(raw)) else { continue };
        list.push(Install { tool: tool.to_string(), version, raw: raw.to_string(), path: path.to_string(), source: "custom".into(), default: false, id: Some(id.to_string()) });
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_rules_and_custom_path() {
        assert!(version_matches("java", "21", "21"));
        assert!(version_matches("maven", "3.9", "3.8"));
        assert!(version_matches("rust", "1.98", "1.98.1"));
        assert!(version_matches("rust", "stable", "1.100.1"));
        assert!(version_matches("go", "1.24", "1.24.4"));
        assert!(!version_matches("node", "22", "26"));
        assert!(version_matches("python", "3.11", "3.11.4"));
        let d = std::env::temp_dir().join(format!("kf-tc-{}", db::new_id()));
        std::fs::create_dir_all(d.join("bin")).unwrap();
        let mvn_name = if cfg!(windows) { "bin/mvn.cmd" } else { "bin/mvn" };
        std::fs::write(d.join(mvn_name), "x").unwrap();
        assert_eq!(resolve_custom("maven", d.to_str().unwrap()).unwrap(), d.join(mvn_name));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn custom_version_token_extraction() {
        assert_eq!(extract_version_token("Python 3.11.4").as_deref(), Some("3.11.4"));
        assert_eq!(extract_version_token("go version go1.26.4 darwin/arm64").as_deref(), Some("1.26.4"));
        assert_eq!(extract_version_token("pip 24.0 from /x").as_deref(), Some("24.0"));
        assert_eq!(extract_version_token("no version here"), None);
    }
}
