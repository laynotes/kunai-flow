use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::Arc, time::Duration};
use tokio::process::Command;

use crate::{crypto, db, state::AppState};

pub struct ServerConn {
    pub host: String,
    pub port: i64,
    pub username: String,
    pub password: String,
    pub remote_dir: String,
}

pub async fn load_server(state: &Arc<AppState>, tenant_id: &str, id: &str) -> Result<ServerConn, String> {
    let row = sqlx::query("SELECT protocol, host, port, username, password_ciphertext, remote_dir FROM server WHERE id = $1 AND tenant_id = $2")
        .bind(id).bind(tenant_id).fetch_optional(&state.db).await.map_err(|e| e.to_string())?
        .ok_or_else(|| "服务器不存在或不属于当前团队".to_string())?;
    let protocol = db::col_str(&row, "protocol");
    if protocol != "sftp" && protocol != "ssh" { return Err(format!("服务器协议 {protocol} 不支持 SSH 执行")); }
    let password = crypto::open(&state.key, &db::col_str(&row, "password_ciphertext")).map_err(|_| "服务器密码解密失败".to_string())?;
    Ok(ServerConn {
        host: db::col_str(&row, "host"),
        port: db::col_i64(&row, "port"), username: db::col_str(&row, "username"), password,
        remote_dir: db::col_str(&row, "remote_dir"),
    })
}

pub struct AskPass { pub dir: PathBuf, pub env: BTreeMap<String, String> }
impl Drop for AskPass { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }

pub fn make_askpass(state: &Arc<AppState>, conn: &ServerConn) -> Result<AskPass, String> {
    let dir = state.cfg.data_dir.join("tmp-ssh").join(db::new_id());
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建临时 SSH 目录失败: {e}"))?;
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok(); }
    let askpass = dir.join("askpass.sh");
    std::fs::write(&askpass, "#!/bin/sh\nprintf '%s\\n' \"$KF_SSH_PASS\"\n").map_err(|e| e.to_string())?;
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700)).ok(); }
    let mut env = BTreeMap::new();
    env.insert("SSH_ASKPASS".into(), msys_path(&askpass.display().to_string()));
    env.insert("SSH_ASKPASS_REQUIRE".into(), "force".into());
    env.insert("KF_SSH_PASS".into(), conn.password.clone());
    Ok(AskPass { dir, env })
}

pub fn quote(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }

/// Windows 路径交给 Git Bash / MSYS 程序时统一用正斜杠：反斜杠路径在
/// SSH_ASKPASS 等环境变量里会被再转义成双反斜杠，导致 ssh 找不到 askpass 脚本
/// （ssh_askpass: exec(...\\askpass.sh): No such file or directory）。
pub fn msys_path(p: &str) -> String {
    if cfg!(windows) { p.replace('\\', "/") } else { p.to_string() }
}

pub fn ssh_cmd(askpass_dir: &Path, conn: &ServerConn, remote_script: &str) -> String {
    let known = askpass_dir.join("known_hosts");
    format!("ssh -p {} -o LogLevel=ERROR -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile={} -o ConnectTimeout=15 -o BatchMode=no -o PreferredAuthentications=password,keyboard-interactive -o NumberOfPasswordPrompts=1 {} {}",
        conn.port, quote(&msys_path(&known.display().to_string())), quote(&format!("{}@{}", conn.username, conn.host)), quote(remote_script))
}

async fn bash_output(script: String, env: BTreeMap<String, String>, timeout_secs: u64) -> Result<(i32, String), String> {
    let fut = Command::new(crate::shell::bash()).arg("-lc").arg(&script).envs(env).stdin(std::process::Stdio::null()).output();
    let out = tokio::time::timeout(Duration::from_secs(timeout_secs), fut).await.map_err(|_| "SSH 操作超时".to_string())?.map_err(|e| e.to_string())?;
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Ok((out.status.code().unwrap_or(1), text))
}

pub async fn exec_output(state: &Arc<AppState>, tenant_id: &str, server_id: &str, cmd: &str, timeout_secs: u64) -> Result<(i32, String), String> {
    let conn = load_server(state, tenant_id, server_id).await?;
    let ap = make_askpass(state, &conn)?;
    let script = ssh_cmd(&ap.dir, &conn, cmd);
    bash_output(script, ap.env.clone(), timeout_secs).await
}

/// 双向同步整个目录（tar over ssh）。to_remote=true 本地上传到服务器。
pub async fn sync_dir(state: &Arc<AppState>, tenant_id: &str, server_id: &str, local_dir: &str, remote_dir: &str, to_remote: bool) -> Result<(), String> {
    let conn = load_server(state, tenant_id, server_id).await?;
    let ap = make_askpass(state, &conn)?;
    // 本地路径交给 Git Bash 的 tar：反斜杠 Windows 路径（如 E:\...\workspaces\01abc）
    // 会被 msys tar 当成不存在的目录（Cannot open: No such file or directory），必须转正斜杠。
    let local_dir = msys_path(local_dir);
    let script = if to_remote {
        let remote_script = format!("mkdir -p {} && tar -xzf - -C {}", quote(remote_dir), quote(remote_dir));
        format!("set -o pipefail; tar -czf - -C {} . | {}", quote(&local_dir), ssh_cmd(&ap.dir, &conn, &remote_script))
    } else {
        let remote_script = format!("cd {} && tar -czf - .", quote(remote_dir));
        format!("set -o pipefail; {} | tar -xzf - -C {}", ssh_cmd(&ap.dir, &conn, &remote_script), quote(&local_dir))
    };
    let (code, out) = bash_output(script, ap.env.clone(), 300).await?;
    if code != 0 { return Err(format!("SSH 同步目录失败 exit={code}: {}", out.chars().take(500).collect::<String>())); }
    Ok(())
}

/// 将已打包的 tar.gz 直接通过 SSH 推送并解压到远端目录（供 Run 级源码包复用）
pub async fn push_tar_gz(state: &Arc<AppState>, tenant_id: &str, server_id: &str, tar_path: &Path, remote_dir: &str) -> Result<(), String> {
    let conn = load_server(state, tenant_id, server_id).await?;
    let ap = make_askpass(state, &conn)?;
    let tar_s = msys_path(&tar_path.display().to_string());
    let remote_script = format!("mkdir -p {} && tar -xzf - -C {}", quote(remote_dir), quote(remote_dir));
    let script = format!("{} < {}", ssh_cmd(&ap.dir, &conn, &remote_script), quote(&tar_s));
    let (code, out) = bash_output(script, ap.env.clone(), 300).await?;
    if code != 0 {
        return Err(format!("SSH 下发源码包失败 exit={code}: {}", out.chars().take(500).collect::<String>()));
    }
    Ok(())
}

pub async fn cleanup_dir(state: &Arc<AppState>, tenant_id: &str, server_id: &str, remote_dir: &str) {
    let Ok(conn) = load_server(state, tenant_id, server_id).await else { return };
    let Ok(ap) = make_askpass(state, &conn) else { return };
    let _ = bash_output(ssh_cmd(&ap.dir, &conn, &format!("rm -rf {}", quote(remote_dir))), ap.env.clone(), 60).await;
}
