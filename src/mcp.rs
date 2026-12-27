use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, process::{Child, ChildStdin, ChildStdout, Command}, sync::Mutex};

struct Inner {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
    next_id: u64,
}

pub struct McpClient {
    bin: String,
    args: Vec<String>,
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Clone)]
pub struct McpServerInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: i64,
    pub actions: Vec<(String, String)>, // (actionId, name)
}

impl McpClient {
    pub fn new(bin: String, args: Vec<String>) -> Self {
        Self { bin, args, inner: Arc::new(Mutex::new(Inner { child: None, stdin: None, stdout: None, next_id: 1 })) }
    }

    async fn ensure_started(inner: &mut Inner, bin: &str, args: &[String]) -> Result<(), String> {
        if inner.child.is_some() {
            if let Some(c) = inner.child.as_mut() {
                if let Ok(None) = c.try_wait() { return Ok(()); }
            }
            inner.child = None;
            inner.stdin = None;
            inner.stdout = None;
        }
        let mut child = Command::new(bin).args(args)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
            .spawn().map_err(|e| format!("MCP 启动失败 ({bin}): {e}"))?;
        inner.stdin = Some(child.stdin.take().ok_or("no stdin")?);
        inner.stdout = Some(BufReader::new(child.stdout.take().ok_or("no stdout")?));
        inner.child = Some(child);
        Self::request(inner, "initialize", json!({
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": { "name": "kunai-flow", "version": "0.1.0" }
        }), 20).await.map_err(|e| { inner.child = None; e })?;
        let note = format!("{}\n", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        if let Some(stdin) = inner.stdin.as_mut() {
            let _ = stdin.write_all(note.as_bytes()).await;
            let _ = stdin.flush().await;
        }
        Ok(())
    }

    async fn request(inner: &mut Inner, method: &str, params: Value, timeout_secs: u64) -> Result<Value, String> {
        let id = inner.next_id;
        inner.next_id += 1;
        let msg = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        if let Some(stdin) = inner.stdin.as_mut() {
            stdin.write_all(msg.as_bytes()).await.map_err(|e| format!("MCP write error: {e}"))?;
            stdin.flush().await.map_err(|e| format!("MCP flush error: {e}"))?;
        } else {
            return Err("MCP stdin unavailable".into());
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
        loop {
            let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remain.is_zero() { return Err(format!("MCP {method} timeout")); }
            let mut line = String::new();
            let read = tokio::time::timeout(remain, async {
                let stdout = inner.stdout.as_mut().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "no stdout"))?;
                stdout.read_line(&mut line).await
            }).await.map_err(|_| format!("MCP {method} timeout"))?.map_err(|e| format!("MCP read error: {e}"))?;
            if read == 0 { return Err("MCP process closed stdout".into()); }
            let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue; };
            if v.get("id").and_then(|x| x.as_u64()) != Some(id) { continue; }
            if let Some(err) = v.get("error") {
                return Err(format!("MCP error: {err}"));
            }
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    pub async fn call_tool(&self, name: &str, arguments: Value, timeout_secs: u64) -> Result<Value, String> {
        let mut guard = self.inner.lock().await;
        Self::ensure_started(&mut guard, &self.bin, &self.args).await?;
        let res = Self::request(&mut guard, "tools/call", json!({ "name": name, "arguments": arguments }), timeout_secs).await
            .map_err(|e| { if e.contains("MCP process") || e.contains("write error") || e.contains("read error") {
                if let Some(mut c) = guard.child.take() { tokio::spawn(async move { let _ = c.kill().await; }); }
                guard.stdin = None; guard.stdout = None;
            } e })?;
        if res.get("isError").and_then(|b| b.as_bool()).unwrap_or(false) {
            let msg = res.get("content").and_then(|c| c.get(0)).and_then(|c| c.get("text"))
                .and_then(|t| t.as_str()).unwrap_or("tool error");
            return Err(format!("MCP tool {name} failed: {msg}"));
        }
        if let Some(sc) = res.get("structuredContent") {
            return Ok(sc.clone());
        }
        if let Some(text) = res.get("content").and_then(|c| c.get(0)).and_then(|c| c.get("text")).and_then(|t| t.as_str()) {
            return Ok(serde_json::from_str::<Value>(text).unwrap_or_else(|_| json!({ "text": text })));
        }
        Ok(res)
    }

    pub async fn list_servers(&self) -> Result<Vec<McpServerInfo>, String> {
        let v = self.call_tool("list_servers", json!({}), 30).await?;
        let arr = v.get("servers").and_then(|s| s.as_array()).cloned().unwrap_or_default();
        Ok(arr.iter().filter_map(|s| {
            let id = s.get("id")?.as_str()?.to_string();
            let name = s.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let host = s.get("host").or_else(|| s.get("ip")).and_then(|x| x.as_str()).unwrap_or("").to_string();
            let port = s.get("port").and_then(|x| x.as_i64()).unwrap_or(22);
            let actions = s.get("actions").and_then(|a| a.as_array()).map(|list| list.iter().filter_map(|a| {
                let aid = a.get("id")?.as_str()?.to_string();
                let aname = a.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
                Some((aid, aname))
            }).collect()).unwrap_or_default();
            Some(McpServerInfo { id, name, host, port, actions })
        }).collect())
    }

    pub async fn resolve_server(&self, target: &str) -> Result<String, String> {
        let servers = self.list_servers().await?;
        let (host_part, port_part) = target.rsplit_once(':').map(|(h, p)| (h, p.parse::<i64>().ok())).unwrap_or((target, None));
        let found = servers.iter().find(|s| s.id == target)
            .or_else(|| servers.iter().find(|s| s.host == host_part && port_part.map(|p| p == s.port).unwrap_or(true)))
            .or_else(|| servers.iter().find(|s| s.name == target));
        found.map(|s| s.id.clone()).ok_or_else(|| format!("KunTerminal 中未找到共享主机或授权被撤销: {target}"))
    }
}
