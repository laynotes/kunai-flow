mod config;
mod exec;
mod git_file;
mod metrics;
mod plugin;
mod probe;
mod ws;

use clap::{Parser, Subcommand};
use kunai_agent_proto::{RegisterRequest, RegisterResponse, SecurityMode};
use std::path::PathBuf;

use crate::config::AgentConfig;

#[derive(Parser)]
#[command(name = "kunai-agent", version, about = "KunAIFlow 轻量跨平台探针与插件执行器")]
struct Cli {
    #[command(subcommand)]
    cmd: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// 启动探针并长连接到 KunAIFlow 控制面（首次接入可传 --enroll-token）
    Start {
        #[arg(long, default_value = "agent.toml")]
        config: PathBuf,
        #[arg(long, env = "KUNAI_AGENT_SERVER")]
        server: Option<String>,
        #[arg(long, env = "KUNAI_AGENT_ENROLL_TOKEN")]
        enroll_token: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, value_delimiter = ',')]
        labels: Vec<String>,
        #[arg(long)]
        security_mode: Option<String>,
        #[arg(long)]
        plugins_dir: Option<PathBuf>,
        #[arg(long)]
        work_dir: Option<PathBuf>,
        #[arg(long)]
        max_concurrency: Option<usize>,
        #[arg(long)]
        verify_plugin_sha256: bool,
    },
    /// 一键生成示例受控插件骨架（含 plugin.json 与入口脚本 SHA-256）
    InitPlugin {
        name: String,
        #[arg(long, default_value = "plugins")]
        dir: PathBuf,
    },
    /// 输出本机探测到的系统信息、Shell、工具链与已加载插件（JSON）
    Probe {
        #[arg(long, default_value = "plugins")]
        plugins_dir: PathBuf,
        #[arg(long)]
        verify_plugin_sha256: bool,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let res = match cli.cmd {
        Commands::Start {
            config,
            server,
            enroll_token,
            name,
            labels,
            security_mode,
            plugins_dir,
            work_dir,
            max_concurrency,
            verify_plugin_sha256,
        } => {
            cmd_start(
                config, server, enroll_token, name, labels, security_mode,
                plugins_dir, work_dir, max_concurrency, verify_plugin_sha256,
            ).await
        }
        Commands::InitPlugin { name, dir } => {
            match plugin::init_plugin_scaffold(&dir, &name) {
                Ok((path, sha)) => {
                    println!("已生成示例插件: {}", path.display());
                    println!("入口脚本 SHA-256: {sha}");
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        Commands::Probe { plugins_dir, verify_plugin_sha256 } => {
            let mut cfg = AgentConfig::default();
            cfg.plugins_dir = plugins_dir;
            cfg.verify_plugin_sha256 = verify_plugin_sha256;
            let list = plugin::scan_plugins(&cfg.plugins_dir, cfg.verify_plugin_sha256);
            let caps = probe::probe_capabilities(&cfg, &list, &[], &[]).await;
            println!("{}", serde_json::to_string_pretty(&caps).unwrap());
            Ok(())
        }
    };
    if let Err(e) = res {
        eprintln!("错误: {e}");
        std::process::exit(1);
    }
}

#[allow(clippy::too_many_arguments)]
async fn cmd_start(
    config_path: PathBuf,
    server: Option<String>,
    enroll_token: Option<String>,
    name: Option<String>,
    labels: Vec<String>,
    security_mode: Option<String>,
    plugins_dir: Option<PathBuf>,
    work_dir: Option<PathBuf>,
    max_concurrency: Option<usize>,
    verify_plugin_sha256: bool,
) -> Result<(), String> {
    let config_existed = config_path.exists();
    let mut cfg = AgentConfig::load_or_default(&config_path)?;
    if let Some(s) = server { cfg.server_url = s; }
    if let Some(n) = name { cfg.name = Some(n); }
    if !labels.is_empty() {
        for l in labels {
            let t = l.trim().to_ascii_lowercase();
            if !t.is_empty() && !cfg.labels.contains(&t) { cfg.labels.push(t); }
        }
    }
    if let Some(sm) = security_mode {
        cfg.security_mode = SecurityMode::parse_loose(&sm)
            .ok_or_else(|| format!("无效安全模式: {sm}（仅支持 full 或 plugin_only）"))?;
    }
    if let Some(p) = plugins_dir { cfg.plugins_dir = p; }
    if let Some(w) = work_dir { cfg.work_dir = w; }
    if let Some(m) = max_concurrency { cfg.max_concurrency = m; }
    if verify_plugin_sha256 { cfg.verify_plugin_sha256 = true; }

    let base_dir = config_path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let abs_base = if base_dir.is_absolute() { base_dir } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(base_dir)
    };
    cfg.normalize_paths(&abs_base);

    let _ = std::fs::create_dir_all(&cfg.work_dir);
    let _ = std::fs::create_dir_all(&cfg.plugins_dir);

    let token = match cfg.read_token()? {
        Some(t) => t,
        None => {
            let et = enroll_token.ok_or("未找到本地 agent.token，首次接入请提供 --enroll-token")?;
            let reg_url = format!("{}/api/agent/register", cfg.server_url);
            let req = RegisterRequest {
                enroll_token: et,
                name: cfg.name.clone(),
                os: Some(std::env::consts::OS.to_string()),
                arch: Some(std::env::consts::ARCH.to_string()),
                hostname: Some(probe::get_hostname()),
                agent_version: Some(env!("CARGO_PKG_VERSION").to_string()),
                security_mode: Some(cfg.security_mode),
                max_concurrency: Some(cfg.max_concurrency),
                labels: cfg.labels.clone(),
            };
            let client = reqwest::Client::new();
            let resp = client.post(&reg_url).json(&req).send().await
                .map_err(|e| format!("注册请求失败 ({reg_url}): {e}"))?;
            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(format!("探针注册失败 HTTP {status}: {body}"));
            }
            let data: RegisterResponse = resp.json().await.map_err(|e| format!("解析注册响应失败: {e}"))?;
            cfg.write_token(&data.agent_token)?;
            if !config_existed {
                cfg.name = Some(data.agent_name.clone());
                let _ = cfg.save(&config_path);
            }
            eprintln!("[agent] 注册成功: {} ({})，Token 已保存至 {}", data.agent_name, data.agent_id, cfg.token_file.display());
            data.agent_token
        }
    };

    ws::run_loop(cfg, token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    use tokio::sync::{mpsc, watch};

    #[test]
    fn version_normalization_and_env_prelude() {
        assert_eq!(probe::version_from_raw("java", r#"openjdk version "1.8.0_342" 2022-07-19"#), Some("8".into()));
        assert_eq!(probe::version_from_raw("java", r#"openjdk version "21.0.4" 2024-07-16"#), Some("21".into()));
        assert_eq!(probe::version_from_raw("node", "v26.15.0"), Some("26".into()));
        assert_eq!(probe::version_from_raw("maven", "Apache Maven 3.8.6 (84538c9988a25aec085021c365c560670ad80f63)"), Some("3.8".into()));
        assert_eq!(probe::version_from_raw("rust", "rustc 1.98.1 (48a229cea 2026-09-01)"), Some("1.98.1".into()));
        assert_eq!(probe::version_from_raw("go", "go version go1.26.4 darwin/arm64"), Some("1.26.4".into()));

        let mut env = BTreeMap::new();
        env.insert("KF_TOOLCHAIN_BIN".into(), "/Library/Java/azul-21/Contents/Home/bin".into());
        env.insert("JAVA_HOME".into(), "/Library/Java/azul-21/Contents/Home".into());
        let pre_unix = exec::build_env_prelude(&env, Some("bash"), false);
        assert!(pre_unix.contains("export PATH='/Library/Java/azul-21/Contents/Home/bin':\"$PATH\";"));
        assert!(pre_unix.contains("export JAVA_HOME='/Library/Java/azul-21/Contents/Home';"));
        let pre_ps = exec::build_env_prelude(&env, Some("powershell"), true);
        assert!(pre_ps.contains("$env:PATH = "));
        assert!(pre_ps.contains("$env:JAVA_HOME = "));
        let pre_cmd = exec::build_env_prelude(&env, Some("cmd"), true);
        assert!(pre_cmd.contains("set \"PATH="));
        assert!(pre_cmd.contains("set \"JAVA_HOME="));
    }

    #[test]
    fn resolve_custom_bin_supports_file_and_home_dir() {
        let dir = std::env::temp_dir().join(format!("kf-resolve-tc-{}", uuid::Uuid::new_v4()));
        let bin_dir = dir.join("Contents/Home/bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let fake = bin_dir.join("java");
        std::fs::write(&fake, "#!/bin/sh\n").unwrap();
        assert_eq!(probe::resolve_custom_bin("java", &dir.display().to_string()), Some(fake.clone()));
        assert_eq!(probe::resolve_custom_bin("java", &fake.display().to_string()), Some(fake));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gbk_decode_and_secret_mask() {
        let (gbk_bytes, _, _) = encoding_rs::GBK.encode("构建成功\r\n");
        assert_eq!(exec::decode_line(&gbk_bytes), "构建成功");
        assert_eq!(exec::decode_line(b"hello utf8\n"), "hello utf8");
        assert_eq!(exec::mask_secrets("token=abcd12345 ok", &["abcd12345".into()]), "token=*** ok");
    }

    #[tokio::test]
    async fn plugin_only_blocks_shell_execution() {
        let dir = std::env::temp_dir().join(format!("kf-agent-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_tx, mut rx) = watch::channel(false);
        let (ltx, mut lrx) = mpsc::unbounded_channel();
        let res = exec::exec_shell(
            "t1", SecurityMode::PluginOnly, &dir, "echo hacked", None,
            &BTreeMap::new(), &[], 10, &mut rx, &ltx,
        ).await;
        assert_ne!(res.exit_code, 0);
        assert!(res.error.unwrap_or_default().contains("plugin_only"));
        let (_, log) = lrx.recv().await.unwrap();
        assert!(log.contains("plugin_only"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn init_plugin_scan_sha256_and_execute() {
        let dir = std::env::temp_dir().join(format!("kf-plugin-test-{}", uuid::Uuid::new_v4()));
        let plugins_dir = dir.join("plugins");
        let work_dir = dir.join("work");
        std::fs::create_dir_all(&work_dir).unwrap();

        let (pdir, _sha) = plugin::init_plugin_scaffold(&plugins_dir, "demo-deploy").unwrap();
        let loaded = plugin::scan_plugins(&plugins_dir, true);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].spec.name, "demo-deploy");

        let (_tx, mut rx) = watch::channel(false);
        let (ltx, mut lrx) = mpsc::unbounded_channel();
        let res = plugin::run_plugin(
            "t2", &loaded, "demo-deploy:deploy", &json!({ "target": "billing" }),
            &work_dir, &BTreeMap::new(), &[], 10, &mut rx, &ltx,
        ).await;
        drop(ltx);
        assert_eq!(res.exit_code, 0, "err={:?}", res.error);
        assert_eq!(res.outputs.get("status").map(String::as_str), Some("ok"));
        let mut logs = Vec::new();
        while let Some((_, l)) = lrx.recv().await { logs.push(l); }
        assert!(logs.iter().any(|l| l.contains("billing")), "logs={logs:?}");

        // 篡改脚本后开启 SHA-256 强校验必须拒绝加载
        #[cfg(windows)]
        let script = pdir.join("run.ps1");
        #[cfg(not(windows))]
        let script = pdir.join("run.sh");
        let mut body = std::fs::read_to_string(&script).unwrap();
        body.push_str("\n# tampered\n");
        std::fs::write(&script, body).unwrap();
        let after_tamper = plugin::scan_plugins(&plugins_dir, true);
        assert!(after_tamper.is_empty(), "tampered plugin must be rejected");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn plain_script_plugin_without_jsonrpc_works() {
        let dir = std::env::temp_dir().join(format!("kf-plain-plugin-{}", uuid::Uuid::new_v4()));
        let pdir = dir.join("plugins").join("plain-op");
        let work_dir = dir.join("work");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::create_dir_all(&work_dir).unwrap();

        #[cfg(not(windows))]
        {
            let sh = pdir.join("op.sh");
            std::fs::write(&sh, "#!/bin/sh\necho \"plain:$KF_ACTION:$KF_PARAM_SVC\"\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(pdir.join("plugin.json"), serde_json::to_string(&json!({
                "name": "plain-op", "entry": ["./op.sh"],
                "actions": [{ "id": "restart", "label": "重启", "params": [] }]
            })).unwrap()).unwrap();
        }
        #[cfg(windows)]
        {
            let ps = pdir.join("op.ps1");
            std::fs::write(&ps, "Write-Output \"plain:${env:KF_ACTION}:${env:KF_PARAM_SVC}\"\n").unwrap();
            std::fs::write(pdir.join("plugin.json"), serde_json::to_string(&json!({
                "name": "plain-op", "entry": ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "./op.ps1"],
                "actions": [{ "id": "restart", "label": "重启", "params": [] }]
            })).unwrap()).unwrap();
        }

        let loaded = plugin::scan_plugins(&dir.join("plugins"), false);
        assert_eq!(loaded.len(), 1);
        let (_tx, mut rx) = watch::channel(false);
        let (ltx, mut lrx) = mpsc::unbounded_channel();
        let res = plugin::run_plugin(
            "t3", &loaded, "plain-op:restart", &json!({ "svc": "orders" }),
            &work_dir, &BTreeMap::new(), &[], 10, &mut rx, &ltx,
        ).await;
        drop(ltx);
        assert_eq!(res.exit_code, 0);
        let mut logs = Vec::new();
        while let Some((_, l)) = lrx.recv().await { logs.push(l); }
        assert!(logs.iter().any(|l| l.contains("plain:restart:orders")), "logs={logs:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
