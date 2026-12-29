use kunai_agent_proto::SecurityMode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalToolchainEntry {
    pub tool: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    #[serde(default = "default_server_url")]
    pub server_url: String,
    #[serde(default = "default_token_file")]
    pub token_file: PathBuf,
    #[serde(default = "default_work_dir")]
    pub work_dir: PathBuf,
    #[serde(default = "default_plugins_dir")]
    pub plugins_dir: PathBuf,
    #[serde(default)]
    pub security_mode: SecurityMode,
    #[serde(default)]
    pub verify_plugin_sha256: bool,
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub toolchains: Vec<LocalToolchainEntry>,
}

fn default_server_url() -> String {
    "http://127.0.0.1:8090".to_string()
}
fn default_token_file() -> PathBuf {
    PathBuf::from("agent.token")
}
fn default_work_dir() -> PathBuf {
    PathBuf::from("workspaces")
}
fn default_plugins_dir() -> PathBuf {
    PathBuf::from("plugins")
}
fn default_max_concurrency() -> usize {
    2
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            server_url: default_server_url(),
            token_file: default_token_file(),
            work_dir: default_work_dir(),
            plugins_dir: default_plugins_dir(),
            security_mode: SecurityMode::Full,
            verify_plugin_sha256: false,
            max_concurrency: default_max_concurrency(),
            labels: Vec::new(),
            name: None,
            toolchains: Vec::new(),
        }
    }
}

impl AgentConfig {
    pub fn load_or_default(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("读取配置文件 {} 失败: {e}", path.display()))?;
        toml::from_str(&raw).map_err(|e| format!("解析配置文件 {} 失败: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("写入配置文件 {} 失败: {e}", path.display()))
    }

    pub fn read_token(&self) -> Result<Option<String>, String> {
        if !self.token_file.exists() {
            return Ok(None);
        }
        let tok = std::fs::read_to_string(&self.token_file)
            .map_err(|e| format!("读取 Token 文件 {} 失败: {e}", self.token_file.display()))?;
        let trimmed = tok.trim().to_string();
        if trimmed.is_empty() { Ok(None) } else { Ok(Some(trimmed)) }
    }

    pub fn write_token(&self, token: &str) -> Result<(), String> {
        if let Some(parent) = self.token_file.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        std::fs::write(&self.token_file, token.trim())
            .map_err(|e| format!("写入 Token 文件 {} 失败: {e}", self.token_file.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.token_file, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn normalize_paths(&mut self, base_dir: &Path) {
        let abs = |p: &PathBuf| -> PathBuf {
            if p.is_absolute() { p.clone() } else { base_dir.join(p) }
        };
        self.token_file = abs(&self.token_file);
        self.work_dir = abs(&self.work_dir);
        self.plugins_dir = abs(&self.plugins_dir);
        self.server_url = self.server_url.trim().trim_end_matches('/').to_string();
        self.max_concurrency = self.max_concurrency.clamp(1, 32);
    }
}
