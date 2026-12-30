use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SecurityMode {
    #[default]
    Full,
    PluginOnly,
}

impl SecurityMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            SecurityMode::Full => "full",
            SecurityMode::PluginOnly => "plugin_only",
        }
    }

    pub fn parse_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => Some(SecurityMode::Full),
            "plugin_only" | "plugin-only" | "pluginonly" => Some(SecurityMode::PluginOnly),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginParamSpec {
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_param_type")]
    pub r#type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub description: Option<String>,
}

fn default_param_type() -> String {
    "string".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginActionSpec {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub params: Vec<PluginParamSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginSpec {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub os: Vec<String>,
    #[serde(default)]
    pub actions: Vec<PluginActionSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomToolProbeSpec {
    pub tool: String,
    pub bin: String,
    #[serde(default)]
    pub version_args: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomPathProbeSpec {
    pub id: String,
    pub tool: String,
    pub bin: String,
    #[serde(default)]
    pub version_args: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolchainReport {
    pub tool: String,
    pub version: String,
    pub path: String,
    #[serde(default)]
    pub raw: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AgentCapabilities {
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub agent_version: String,
    #[serde(default)]
    pub security_mode: SecurityMode,
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
    #[serde(default)]
    pub shells: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub toolchains: Vec<ToolchainReport>,
    #[serde(default)]
    pub plugins: Vec<PluginSpec>,
}

fn default_max_concurrency() -> usize {
    2
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskKind {
    Shell {
        cmd: String,
        #[serde(default)]
        shell: Option<String>,
    },
    Plugin {
        action_id: String,
        #[serde(default)]
        params: Value,
    },
    GitCheckout {
        repo_url: String,
        branch: String,
        #[serde(default)]
        git_token: Option<String>,
    },
    FetchSource {
        download_url: String,
        task_token: String,
    },
    CollectFiles {
        patterns: Vec<String>,
        upload_url: String,
        task_token: String,
    },
    Cleanup,
}

impl TaskKind {
    pub fn kind_name(&self) -> &'static str {
        match self {
            TaskKind::Shell { .. } => "shell",
            TaskKind::Plugin { .. } => "plugin",
            TaskKind::GitCheckout { .. } => "git_checkout",
            TaskKind::FetchSource { .. } => "fetch_source",
            TaskKind::CollectFiles { .. } => "collect_files",
            TaskKind::Cleanup => "cleanup",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DispatchTask {
    pub task_id: String,
    pub build_id: String,
    pub workdir_key: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    pub payload: TaskKind,
}

fn default_timeout() -> u64 {
    600
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskResultPayload {
    pub task_id: String,
    pub exit_code: i32,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
    #[serde(default)]
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AgentMetrics {
    #[serde(default)]
    pub cpu_percent: f32,
    #[serde(default)]
    pub mem_used_bytes: u64,
    #[serde(default)]
    pub mem_total_bytes: u64,
    #[serde(default)]
    pub disk_used_bytes: u64,
    #[serde(default)]
    pub disk_total_bytes: u64,
    #[serde(default)]
    pub load_avg_1m: f32,
    #[serde(default)]
    pub uptime_secs: u64,
    #[serde(default)]
    pub sampled_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentToServer {
    Hello {
        capabilities: AgentCapabilities,
    },
    Heartbeat {
        #[serde(default)]
        running_tasks: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metrics: Option<AgentMetrics>,
    },
    LogChunk {
        task_id: String,
        seq: i64,
        stream: String,
        line: String,
        ts: String,
    },
    TaskResult(TaskResultPayload),
    ProbeReport {
        capabilities: AgentCapabilities,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerToAgent {
    Welcome {
        agent_id: String,
        agent_name: String,
        heartbeat_secs: u64,
        #[serde(default)]
        custom_types: Vec<CustomToolProbeSpec>,
        #[serde(default)]
        custom_paths: Vec<CustomPathProbeSpec>,
    },
    Dispatch(DispatchTask),
    CancelTask {
        task_id: String,
    },
    RequestProbe {
        #[serde(default)]
        custom_types: Vec<CustomToolProbeSpec>,
        #[serde(default)]
        custom_paths: Vec<CustomPathProbeSpec>,
    },
    Shutdown {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub enroll_token: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub hostname: Option<String>,
    #[serde(default)]
    pub agent_version: Option<String>,
    #[serde(default)]
    pub security_mode: Option<SecurityMode>,
    #[serde(default)]
    pub max_concurrency: Option<usize>,
    #[serde(default)]
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterResponse {
    pub agent_id: String,
    pub agent_name: String,
    pub agent_token: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_caps() -> AgentCapabilities {
        AgentCapabilities {
            os: "windows".into(),
            arch: "x86_64".into(),
            hostname: "win-pack-01".into(),
            agent_version: "0.1.0".into(),
            security_mode: SecurityMode::PluginOnly,
            max_concurrency: 2,
            shells: vec!["pwsh".into(), "powershell".into(), "cmd".into()],
            labels: vec!["windows".into(), "pack".into()],
            toolchains: vec![ToolchainReport {
                tool: "node".into(),
                version: "20".into(),
                path: "C:\\Program Files\\nodejs\\node.exe".into(),
                raw: "v20.11.0".into(),
                source: "auto".into(),
                default: true,
                id: None,
            }],
            plugins: vec![PluginSpec {
                name: "iis-deploy".into(),
                version: "1.0.0".into(),
                description: "IIS deploy".into(),
                os: vec!["windows".into()],
                actions: vec![PluginActionSpec {
                    id: "restart".into(),
                    label: "重启站点".into(),
                    description: "Restart site".into(),
                    params: vec![PluginParamSpec {
                        key: "site_name".into(),
                        label: "站点名".into(),
                        r#type: "string".into(),
                        required: true,
                        default: Some(json!("Default Web Site")),
                        description: None,
                    }],
                }],
            }],
        }
    }

    #[test]
    fn roundtrip_agent_to_server() {
        let msgs = vec![
            AgentToServer::Hello { capabilities: sample_caps() },
            AgentToServer::Heartbeat { running_tasks: vec!["t1".into()], metrics: None },
            AgentToServer::Heartbeat {
                running_tasks: vec!["t2".into()],
                metrics: Some(AgentMetrics {
                    cpu_percent: 23.5,
                    mem_used_bytes: 1024,
                    mem_total_bytes: 4096,
                    disk_used_bytes: 2048,
                    disk_total_bytes: 8192,
                    load_avg_1m: 1.25,
                    uptime_secs: 3600,
                    sampled_at: "2026-12-30 00:00:00.000".into(),
                }),
            },
            AgentToServer::LogChunk {
                task_id: "t1".into(),
                seq: 1,
                stream: "stdout".into(),
                line: "hello".into(),
                ts: "2026-12-29 00:00:00.000".into(),
            },
            AgentToServer::TaskResult(TaskResultPayload {
                task_id: "t1".into(),
                exit_code: 0,
                error: None,
                outputs: BTreeMap::from([("version".into(), "1.2.3".into())]),
                duration_ms: 42,
            }),
            AgentToServer::ProbeReport { capabilities: sample_caps() },
        ];
        for m in msgs {
            let s = serde_json::to_string(&m).unwrap();
            let back: AgentToServer = serde_json::from_str(&s).unwrap();
            assert_eq!(m, back);
        }
        // Legacy heartbeat frame without metrics must still deserialize cleanly
        let legacy_hb: AgentToServer = serde_json::from_str(r#"{"type":"heartbeat","running_tasks":["t1"]}"#).unwrap();
        assert_eq!(legacy_hb, AgentToServer::Heartbeat { running_tasks: vec!["t1".into()], metrics: None });
    }

    #[test]
    fn roundtrip_server_to_agent() {
        let payloads = vec![
            TaskKind::Shell { cmd: "echo hi".into(), shell: Some("powershell".into()) },
            TaskKind::Plugin { action_id: "demo:restart".into(), params: json!({"svc": "api"}) },
            TaskKind::GitCheckout {
                repo_url: "https://example.com/repo.git".into(),
                branch: "main".into(),
                git_token: Some("tok".into()),
            },
            TaskKind::FetchSource {
                download_url: "/api/agent/tasks/t1/source.tar.gz".into(),
                task_token: "tt1".into(),
            },
            TaskKind::CollectFiles {
                patterns: vec!["dist/*".into()],
                upload_url: "/api/agent/tasks/t2/files".into(),
                task_token: "tt2".into(),
            },
            TaskKind::Cleanup,
        ];
        let mut msgs = vec![
            ServerToAgent::Welcome {
                agent_id: "a1".into(),
                agent_name: "win-1".into(),
                heartbeat_secs: 15,
                custom_types: vec![CustomToolProbeSpec {
                    tool: "python".into(),
                    bin: "python3".into(),
                    version_args: "--version".into(),
                }],
                custom_paths: vec![CustomPathProbeSpec {
                    id: "cp1".into(),
                    tool: "java".into(),
                    bin: "java".into(),
                    version_args: "-version".into(),
                    path: "/Library/Java/JavaVirtualMachines/azul-21.0.4/Contents/Home".into(),
                }],
            },
            ServerToAgent::CancelTask { task_id: "t1".into() },
            ServerToAgent::RequestProbe {
                custom_types: vec![],
                custom_paths: vec![CustomPathProbeSpec {
                    id: "cp2".into(),
                    tool: "node".into(),
                    bin: "node".into(),
                    version_args: "-v".into(),
                    path: "/opt/node22".into(),
                }],
            },
            ServerToAgent::Shutdown { reason: "disabled".into() },
        ];
        // Legacy request_probe frame without fields must still deserialize cleanly
        let legacy: ServerToAgent = serde_json::from_str(r#"{"type":"request_probe"}"#).unwrap();
        assert_eq!(legacy, ServerToAgent::RequestProbe { custom_types: vec![], custom_paths: vec![] });
        for (i, payload) in payloads.into_iter().enumerate() {
            msgs.push(ServerToAgent::Dispatch(DispatchTask {
                task_id: format!("t{i}"),
                build_id: "b1".into(),
                workdir_key: "b1".into(),
                env: BTreeMap::from([("FOO".into(), "bar".into())]),
                secrets: vec!["sec".into()],
                timeout_secs: 120,
                payload,
            }));
        }
        for m in msgs {
            let s = serde_json::to_string(&m).unwrap();
            let back: ServerToAgent = serde_json::from_str(&s).unwrap();
            assert_eq!(m, back);
        }
    }

    #[test]
    fn roundtrip_register() {
        let req = RegisterRequest {
            enroll_token: "kfe_abc".into(),
            name: Some("node-1".into()),
            os: Some("linux".into()),
            arch: Some("aarch64".into()),
            hostname: Some("host".into()),
            agent_version: Some("0.1.0".into()),
            security_mode: Some(SecurityMode::PluginOnly),
            max_concurrency: Some(4),
            labels: vec!["prod".into()],
        };
        let back: RegisterRequest = serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
        assert_eq!(req, back);

        let resp = RegisterResponse {
            agent_id: "a1".into(),
            agent_name: "node-1".into(),
            agent_token: "kfa_xyz".into(),
        };
        let rback: RegisterResponse = serde_json::from_str(&serde_json::to_string(&resp).unwrap()).unwrap();
        assert_eq!(resp, rback);
    }
}
