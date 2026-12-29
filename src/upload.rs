use std::{path::PathBuf, sync::Arc};
use tokio::process::Command;

use crate::{crypto, db, state::AppState};

struct TmpDir(PathBuf);
impl Drop for TmpDir {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn q(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }

/// sftp 没有 mkdir -p，只能逐级 mkdir：前缀 `-` 忽略"已存在/无权限"错误，`@` 不回显命令。
/// 真正建不出来时后面的 `cd` 会失败并中止，所以逐级失败信息可以安全过滤。
fn sftp_mkdirs(remote_dir: &str) -> String {
    let mut out = String::new();
    let mut cur = String::new();
    let abs = remote_dir.starts_with('/');
    for seg in remote_dir.split('/').filter(|s| !s.is_empty() && *s != "." && *s != "..") {
        if !cur.is_empty() || abs { cur.push('/'); }
        cur.push_str(seg);
        out.push_str(&format!("-@mkdir {}\n", q(&cur)));
    }
    out
}

/// 去掉逐级 mkdir 时上级目录已存在/无权限产生的 `remote mkdir "...": Failure` 噪音
fn filter_sftp_stderr(se: &str) -> String {
    se.lines().filter(|l| {
        let t = l.trim();
        !t.is_empty() && !(t.starts_with("remote mkdir ") && t.ends_with(": Failure"))
    }).collect::<Vec<_>>().join("\n")
}

/// 通过系统 sftp/curl 上传文件；files 为空时仅做连接与登录探测。
pub async fn upload_files(
    s: &Arc<AppState>, tenant_id: &str, server_id: &str,
    files: &[String], remote_dir_override: Option<&str>,
) -> Result<(i32, String), String> {
    let row = sqlx::query("SELECT name, protocol, host, port, username, password_ciphertext, remote_dir FROM server WHERE id = $1 AND tenant_id = $2")
        .bind(server_id).bind(tenant_id).fetch_optional(&s.db).await
        .map_err(|e| e.to_string())?.ok_or_else(|| "服务器不存在或不属于当前团队".to_string())?;
    let server_name = db::col_str(&row, "name");
    let protocol = db::col_str(&row, "protocol");
    let host = db::col_str(&row, "host");
    let port = db::col_i64(&row, "port");
    let username = db::col_str(&row, "username");
    let password = crypto::open(&s.key, &db::col_str(&row, "password_ciphertext")).map_err(|_| "服务器密码解密失败".to_string())?;
    let remote_dir = remote_dir_override.filter(|v| !v.trim().is_empty()).map(|v| v.trim().to_string())
        .unwrap_or_else(|| db::col_str(&row, "remote_dir"));
    let remote_dir = if remote_dir.is_empty() { ".".to_string() } else { remote_dir };
    if host.is_empty() || username.is_empty() || port < 1 || port > 65535 { return Err("服务器配置不完整".into()); }

    let tmp = s.cfg.data_dir.join("tmp-upload").join(db::new_id());
    std::fs::create_dir_all(&tmp).map_err(|e| format!("创建临时目录失败: {e}"))?;
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700)).ok(); }
    let _guard = TmpDir(tmp.clone());
    let mut out = Vec::new();
    out.push(format!("目标服务器: {server_name}（{protocol}://{username}@{host}:{port}）"));
    out.push(format!("远程目录: {remote_dir}"));

    if protocol == "sftp" || protocol == "ssh" {
        let askpass = tmp.join("askpass.sh");
        std::fs::write(&askpass, "#!/bin/sh\nprintf '%s\\n' \"$KF_SSH_PASS\"\n").map_err(|e| e.to_string())?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700)).ok(); }
        if !files.is_empty() { out.push(format!("确保远程目录存在（不存在则逐级创建）: {remote_dir}")); }
        let mut batch = if files.is_empty() { "pwd\n".to_string() } else { format!("{}cd {}\n", sftp_mkdirs(&remote_dir), q(&remote_dir)) };
        for f in files {
            let name = PathBuf::from(f).file_name().unwrap_or_default().to_string_lossy().to_string();
            out.push(format!("SFTP 上传 {f} -> {remote_dir}/{name}"));
            // Git Bash 的 sftp 不认反斜杠 Windows 路径，统一转正斜杠
            batch.push_str(&format!("put {} {}\n", q(&crate::ssh::msys_path(f)), q(&name)));
        }
        batch.push_str("bye\n");
        let batch_file = tmp.join("batch.txt");
        std::fs::write(&batch_file, batch).map_err(|e| e.to_string())?;
        let known = tmp.join("known_hosts");
        let target = format!("{username}@{host}");
        let o = tokio::time::timeout(std::time::Duration::from_secs(180), Command::new("sftp")
            .args(["-P", &port.to_string(), "-o", "StrictHostKeyChecking=accept-new",
                "-o", &format!("UserKnownHostsFile={}", crate::ssh::msys_path(&known.display().to_string())),
                "-o", "ConnectTimeout=15", "-o", "BatchMode=no", "-o", "LogLevel=ERROR",
                "-o", "PreferredAuthentications=password,keyboard-interactive", "-o", "NumberOfPasswordPrompts=1",
                "-b", &crate::ssh::msys_path(&batch_file.display().to_string()), &target])
            .env("SSH_ASKPASS", crate::ssh::msys_path(&askpass.display().to_string()))
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("KF_SSH_PASS", &password)
            .stdin(std::process::Stdio::null()).output()).await.map_err(|_| "SFTP 连接/上传超时".to_string())?.map_err(|e| e.to_string())?;
        if !files.is_empty() { out.push(format!("SFTP 上传结果: {}", if o.status.success() { "成功" } else { "失败" })); }
        let so = String::from_utf8_lossy(&o.stdout).chars().take(3000).collect::<String>();
        if !so.trim().is_empty() { out.push(so); }
        let se = filter_sftp_stderr(&String::from_utf8_lossy(&o.stderr)).chars().take(1000).collect::<String>();
        if !se.trim().is_empty() { out.push(se); }
        Ok((o.status.code().unwrap_or(1), out.join("\n").trim().to_string()))
    } else if protocol == "ftp" {
        let netrc = tmp.join(".netrc");
        std::fs::write(&netrc, format!("machine {host} login {username} password {password}\n")).map_err(|e| e.to_string())?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&netrc, std::fs::Permissions::from_mode(0o600)).ok(); }
        let mut code = 0;
        if files.is_empty() {
            let url = format!("ftp://{host}:{port}/{}/", remote_dir.trim_start_matches('/'));
            let o = tokio::time::timeout(std::time::Duration::from_secs(30), Command::new("curl")
                .args(["-sS", "--disable-epsv", "--connect-timeout", "15", "--max-time", "20", "--netrc-file", &netrc.display().to_string(), "--list-only", &url])
                .output()).await.map_err(|_| "FTP 连接超时".to_string())?.map_err(|e| e.to_string())?;
            code = o.status.code().unwrap_or(1);
            out.push(format!("FTP 探测 {url} -> {}", if code == 0 { "成功" } else { "失败" }));
            let se = String::from_utf8_lossy(&o.stderr).chars().take(1000).collect::<String>();
            if !se.trim().is_empty() { out.push(se); }
        } else {
            for f in files {
                let name = PathBuf::from(f).file_name().unwrap_or_default().to_string_lossy().to_string();
                let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
                let url = format!("ftp://{host}:{port}/{}/{name}", remote_dir.trim_start_matches('/'));
                out.push(format!("FTP 上传 {f} ({:.1} KiB) -> {url}", size as f64 / 1024.0));
                let o = tokio::time::timeout(std::time::Duration::from_secs(120), Command::new("curl")
                    .args(["-sS", "--disable-epsv", "--ftp-create-dirs", "--connect-timeout", "15", "--max-time", "120", "--netrc-file", &netrc.display().to_string(), "-T", f, &url])
                    .output()).await.map_err(|_| "FTP 上传超时".to_string())?.map_err(|e| e.to_string())?;
                if !o.status.success() { code = o.status.code().unwrap_or(1); }
                out.push(format!("  结果: {name} -> {}", if o.status.success() { "成功" } else { "失败" }));
                let se = String::from_utf8_lossy(&o.stderr).chars().take(1000).collect::<String>();
                if !se.trim().is_empty() { out.push(se); }
            }
        }
        Ok((code, out.join("\n").trim().to_string()))
    } else {
        Err(format!("不支持的服务器协议: {protocol}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sftp_mkdirs_absolute_and_relative() {
        assert_eq!(sftp_mkdirs("/home/a/b"), "-@mkdir '/home'\n-@mkdir '/home/a'\n-@mkdir '/home/a/b'\n");
        assert_eq!(sftp_mkdirs("rel/a/b"), "-@mkdir 'rel'\n-@mkdir 'rel/a'\n-@mkdir 'rel/a/b'\n");
        assert_eq!(sftp_mkdirs("."), "");
    }

    #[test]
    fn filter_mkdir_noise_keeps_real_errors() {
        let se = "remote mkdir \"/home\": Failure\nremote mkdir \"/home/u\": Failure\nremote /x: No such file or directory\n";
        assert_eq!(filter_sftp_stderr(se), "remote /x: No such file or directory");
    }
}
