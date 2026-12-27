use std::{collections::BTreeMap, path::PathBuf};
use tokio::process::Command;

use crate::{db, engine, state::AppState};

pub struct GitAskPass {
    pub dir: PathBuf,
    pub env: BTreeMap<String, String>,
    pub secret: String,
}

impl Drop for GitAskPass {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn username_for_token(token: &str) -> String {
    if token.starts_with("glpat-") || token.starts_with("glrt-") { "oauth2".into() } else { "x-access-token".into() }
}

pub fn make_askpass(token: &str) -> Result<GitAskPass, String> {
    let dir = std::env::temp_dir().join(format!("kf-askpass-{}", db::new_id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建临时认证目录失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok();
    }
    let script_path = dir.join("askpass.sh");
    let content = "#!/bin/sh\ncase \"$1\" in *Username*|*username*) printf '%s\\n' \"$KF_GIT_USER\" ;; *) printf '%s\\n' \"$KF_GIT_TOKEN\" ;; esac\n";
    std::fs::write(&script_path, content).map_err(|e| format!("写认证脚本失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o700)).ok();
    }
    let mut env = BTreeMap::new();
    env.insert("GIT_ASKPASS".into(), script_path.display().to_string());
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("KF_GIT_USER".into(), username_for_token(token));
    env.insert("KF_GIT_TOKEN".into(), token.to_string());
    Ok(GitAskPass { dir, env, secret: token.to_string() })
}

pub fn plain_git_env() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    m
}

pub fn friendly_git_error(stderr: &str) -> String {
    if stderr.contains("could not read Username") || stderr.contains("Authentication failed") || stderr.contains("Invalid username or token") {
        "Git 鉴权失败：该仓库是私有仓库（或令牌无权限）。请在「私有仓库访问令牌」中填写有读权限的 GitHub Token（repo 权限）/ GitLab Token".into()
    } else if stderr.contains("Repository not found") || stderr.contains("not found") {
        format!("仓库不存在或无权限访问：请确认仓库地址和访问令牌是否正确（{stderr}）")
    } else {
        stderr.chars().take(300).collect::<String>()
    }
}

pub async fn decrypt_cred(state: &std::sync::Arc<AppState>, tenant_id: &str, cred_id: &str) -> Option<String> {
    if cred_id.is_empty() { return None; }
    engine::decrypt_credential(state, tenant_id, cred_id).await.ok()
}
