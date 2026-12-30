use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub addr: String,
    pub data_dir: PathBuf,
    pub db_url: String,
    pub kunaiproxy_url: String,
    pub kunaiproxy_key: String,
    pub kunaiproxy_model: String,
    pub mcp_bin: String,
    pub mcp_args: Vec<String>,
    pub max_concurrent_builds: usize,
    pub web_dir: PathBuf,
    pub public_url: String,
    pub cors_origins: Vec<String>,
}

impl Config {
    pub fn from_env() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        let data_dir = PathBuf::from(std::env::var("KUNAIFLOW_DATA_DIR").unwrap_or_else(|_| format!("{home}/.kunai-flow")));
        // 相对路径会让后续 workdir 相对不同 cwd 解析（如 git clone 用 current_dir=data_dir 导致嵌套目录），统一转绝对路径
        let data_dir = if data_dir.is_absolute() { data_dir } else {
            std::env::current_dir().map(|cwd| cwd.join(&data_dir)).unwrap_or(data_dir)
        };
        std::fs::create_dir_all(&data_dir).ok();
        let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://postgres@127.0.0.1:5432/kunaiflow".to_string());
        let mcp_bin = std::env::var("KUNTERMINAL_MCP_BIN").unwrap_or_else(|_| {
            if cfg!(target_os = "macos") { "/Applications/KunTerminal.app/Contents/MacOS/KunTerminal".into() } else { "KunTerminal".into() }
        });
        let mcp_args = std::env::var("KUNTERMINAL_MCP_ARGS").ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| vec!["--mcp-stdio".into()]);
        Self {
            addr: std::env::var("KUNAIFLOW_ADDR").unwrap_or_else(|_| "127.0.0.1:8090".into()),
            data_dir,
            db_url,
            kunaiproxy_url: std::env::var("KUNAIPROXY_URL").unwrap_or_else(|_| "http://127.0.0.1:18888".into()),
            kunaiproxy_key: std::env::var("KUNAIPROXY_API_KEY").unwrap_or_default(),
            kunaiproxy_model: std::env::var("KUNAIPROXY_MODEL").unwrap_or_default(),
            mcp_bin,
            mcp_args,
            max_concurrent_builds: std::env::var("KUNAIFLOW_MAX_CONCURRENT_BUILDS").ok().and_then(|s| s.parse().ok()).unwrap_or(4),
            web_dir: std::env::var("KUNAIFLOW_WEB_DIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("web/dist")),
            public_url: std::env::var("KUNAIFLOW_PUBLIC_URL").unwrap_or_default().trim().trim_end_matches('/').to_string(),
            cors_origins: std::env::var("KUNAIFLOW_CORS_ORIGINS")
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }
}
