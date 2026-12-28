use std::{collections::HashSet, path::{Path, PathBuf}, sync::Arc};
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

fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())) }

pub fn bin_name(tool: &str) -> &'static str {
    match tool { "java" => "java", "node" => "node", "maven" => "mvn", "rust" => "rustc", "go" => "go", _ => "" }
}

fn push_glob(out: &mut Vec<PathBuf>, pat: &str) {
    let pat = if let Some(rest) = pat.strip_prefix("~/") { home().join(rest).display().to_string() } else { pat.to_string() };
    if let Ok(it) = glob::glob(&pat) { out.extend(it.flatten()); }
}

fn candidate_bins(tool: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let pats: &[&str] = match tool {
        "java" => &["~/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java", "/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java", "~/.sdkman/candidates/java/*/bin/java", "/usr/lib/jvm/*/bin/java"],
        "node" => &["~/.nvm/versions/node/*/bin/node", "~/.fnm/node-versions/*/installation/bin/node", "~/.volta/tools/image/node/*/bin/node", "/usr/local/n/versions/node/*/bin/node", "/opt/homebrew/opt/node*/bin/node", "/usr/local/opt/node*/bin/node"],
        "maven" => &["~/.sdkman/candidates/maven/*/bin/mvn", "~/apps/apache-maven-*/bin/mvn", "/opt/apache-maven-*/bin/mvn", "/usr/share/maven/bin/mvn", "/opt/homebrew/opt/maven/bin/mvn", "/usr/local/opt/maven/bin/mvn"],
        "rust" => &["~/.rustup/toolchains/*/bin/rustc"],
        "go" => &["/usr/local/go/bin/go", "/usr/local/go*/bin/go", "~/sdk/go*/bin/go", "/opt/homebrew/opt/go/bin/go"],
        _ => &[],
    };
    for pat in pats { push_glob(&mut out, pat); }
    out
}

fn which(bin: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").ok()?;
    path.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join(bin)).find(|p| p.is_file())
}

/// 用户填的可以是可执行文件本身，也可以是安装目录
pub fn resolve_custom_bin(bin: &str, raw_path: &str) -> Option<PathBuf> {
    let raw = raw_path.trim();
    if raw.is_empty() { return None; }
    let p = if let Some(rest) = raw.strip_prefix("~/") { home().join(rest) } else { PathBuf::from(raw) };
    if p.is_file() { return Some(p); }
    for c in [p.join(bin), p.join("bin").join(bin), p.join("Contents/Home/bin").join(bin), p.join("Home/bin").join(bin)] {
        if c.is_file() { return Some(c); }
    }
    None
}

pub fn resolve_custom(tool: &str, raw_path: &str) -> Option<PathBuf> {
    resolve_custom_bin(bin_name(tool), raw_path)
}

pub async fn probe_bin(bin: &Path, tool: &str) -> Option<(String, String)> {
    let args: &[&str] = match tool {
        "java" => &["-version"],
        "node" => &["-v"],
        "maven" => &["-version"],
        "rust" => &["--version"],
        "go" => &["version"],
        _ => return None,
    };
    let out = Command::new(bin).args(args).output().await.ok()?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let first = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let version = version_from_raw(tool, first)?;
    Some((version, first.to_string()))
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

pub async fn probe_custom_bin(bin: &Path, version_args: &str) -> Option<(String, String)> {
    let args: Vec<&str> = version_args.split_whitespace().collect();
    let out = Command::new(bin).args(if args.is_empty() { vec!["--version"] } else { args }).output().await.ok()?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let first = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let version = extract_version_token(first)?;
    Some((version, first.to_string()))
}

pub fn version_matches(tool: &str, want: &str, got: &str) -> bool {
    match tool {
        "java" | "node" => got == want,
        "maven" => got == want || (want == "3.9" && got == "3.8"),
        "rust" => want == "stable" || got == want || got.starts_with(&format!("{want}.")),
        _ => got == want || got.starts_with(&format!("{want}.")),
    }
}

pub async fn detect_installs(state: &Arc<AppState>, tenant_id: &str) -> Vec<Install> {
    let mut out: Vec<Install> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for tool in TOOLS {
        let mut bins: Vec<(PathBuf, bool)> = Vec::new();
        if let Some(b) = which(bin_name(tool)) { bins.push((b, true)); }
        for b in candidate_bins(tool) { if b.is_file() { bins.push((b, false)); } }
        for (b, is_default) in bins {
            if let Some((version, raw)) = probe_bin(&b, tool).await {
                if !seen.insert(format!("{}:{}", tool, version)) { continue; }
                out.push(Install { tool: tool.into(), version, raw, path: b.display().to_string(), source: "auto".into(), default: is_default, id: None });
            }
        }
        let rows = sqlx::query("SELECT id, path FROM toolchain_install WHERE tenant_id = $1 AND tool = $2 AND server_id = '' ORDER BY created_at")
            .bind(tenant_id).bind(tool).fetch_all(&state.db).await.unwrap_or_default();
        for r in rows {
            let id = db::col_str(&r, "id");
            let p = db::col_str(&r, "path");
            let bin = resolve_custom(tool, &p);
            let probed = match &bin { Some(b) => probe_bin(b, tool).await, None => None };
            match (bin, probed) {
                (Some(b), Some((version, raw))) => out.push(Install { tool: tool.into(), version, raw, path: b.display().to_string(), source: "custom".into(), default: false, id: Some(id) }),
                _ => out.push(Install { tool: tool.into(), version: "?".into(), raw: "路径不可用".into(), path: p, source: "custom".into(), default: false, id: Some(id) }),
            }
        }
    }
    for ct in load_custom_types(state, tenant_id).await {
        let mut bins: Vec<(PathBuf, bool)> = Vec::new();
        if let Some(b) = which(&ct.bin) { bins.push((b, true)); }
        for (b, is_default) in bins {
            if let Some((version, raw)) = probe_custom_bin(&b, &ct.version_args).await {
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
            let probed = match &bin { Some(b) => probe_custom_bin(b, &ct.version_args).await, None => None };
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
        std::fs::write(d.join("bin/mvn"), "x").unwrap();
        assert_eq!(resolve_custom("maven", d.to_str().unwrap()).unwrap(), d.join("bin/mvn"));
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
