use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap}, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, AtomicI64, Ordering}, Arc}, time::{Duration, Instant}};
use tokio::{io::{AsyncBufReadExt, BufReader}, process::Command};

use crate::{crypto, db, state::AppState};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub kind: String,
    #[serde(default)] pub id: Option<String>,
    #[serde(default)] pub next: Option<Vec<String>>,
    #[serde(default, alias = "if", alias = "condition")] pub if_expr: Option<String>,
    #[serde(default, alias = "timeoutSeconds", alias = "timeout")] pub timeout_secs: Option<i64>,
    #[serde(default)] pub retries: Option<i64>,
    #[serde(default, alias = "continueOnError", alias = "continue-on-error")] pub continue_on_error: Option<bool>,
    #[serde(default)] pub position: Option<Value>,
    #[serde(default)] pub target: Option<String>,
    #[serde(default)] pub cmd: Option<String>,
    #[serde(default, alias = "actionId")] pub action_id: Option<String>,
    #[serde(default)] pub openapi: Option<String>,
    #[serde(default)] pub services: Option<Vec<String>>,
    #[serde(default)] pub base_url: Option<String>,
    #[serde(default)] pub script: Option<String>,
    #[serde(default)] pub image: Option<String>,
    #[serde(default)] pub approvers: Option<Vec<String>>,
    #[serde(default)] pub group: Option<String>,
    #[serde(default)] pub server_id: Option<String>,
    #[serde(default)] pub local: Option<String>,
    #[serde(default)] pub remote_dir: Option<String>,
    #[serde(default)] pub shell: Option<String>,
    #[serde(default, alias = "pluginParams")] pub plugin_params: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StepState {
    pub name: String,
    pub kind: String,
    pub status: String,
    pub duration_ms: i64,
    pub exit_code: i64,
    #[serde(default)] pub index: Option<usize>,
}

#[derive(Clone)]
struct BCtx {
    state: Arc<AppState>,
    tenant_id: String,
    build_id: String,
    seq: Arc<AtomicI64>,
    secrets: Arc<Vec<String>>,
    secret_keys: Arc<std::collections::HashSet<String>>,
    workdir: String,
    env: BTreeMap<String, String>,
    params: BTreeMap<String, String>,
    branch: String,
    cancel: Arc<AtomicBool>,
    target_kind: String,
    target_server: Option<String>,
    local_workdir: String,
    step_name: String,
    resolved_agent_id: Option<String>,
    agent_os: Option<String>,
    agent_security_mode: Option<String>,
}

impl BCtx {
    async fn log(&self, stream: &str, raw: &str) {
        let line = crypto::mask_secrets(raw, &self.secrets);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let ts = db::now_ts();
        let r = sqlx::query("INSERT INTO build_log (id, tenant_id, build_id, seq, ts, stream, line, step_name) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
            .bind(db::new_id()).bind(&self.tenant_id).bind(&self.build_id).bind(seq).bind(&ts).bind(stream).bind(&line).bind(&self.step_name)
            .execute(&self.state.db).await;
        if let Err(e) = r { tracing::warn!("log persist failed: {e}"); }
        let _ = self.state.log_tx.send(json!({
            "build_id": self.build_id, "seq": seq, "ts": ts, "stream": stream, "line": line, "step_name": self.step_name
        }).to_string());
    }

    fn cancelled(&self) -> bool { self.cancel.load(Ordering::Relaxed) }

    async fn log_exec_context(&self) {
        for line in format_exec_context(&self.branch, &self.params, &self.env, &self.secret_keys) {
            self.log("stdout", &line).await;
        }
    }

    fn substitute(&self, s: &str) -> String {
        // 展开平台变量：${inputs.X} / ${params.X} / ${env.X} / ${secrets.X}（兼容 ${{ ... }}；inputs.BRANCH 取构建分支）
        let mut out = expand_expressions(s, &self.params, &self.env, &self.branch);
        for (k, v) in &self.params {
            out = out.replace(&format!("${{{k}}}"), &shell_quote(v));
            out = out.replace(&format!("{{{{{k}}}}}"), v);
        }
        out
    }

    // 非 shell 字段（如上传远端目录）用：展开变量但不做 shell 引号转义
    fn substitute_plain(&self, s: &str) -> String {
        let mut out = expand_expressions(s, &self.params, &self.env, &self.branch);
        for (k, v) in &self.params {
            out = out.replace(&format!("${{{k}}}"), v);
            out = out.replace(&format!("{{{{{k}}}}}"), v);
        }
        out
    }

    fn substitute_json_plain(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.substitute_plain(s)),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.substitute_json_plain(x)).collect()),
            Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), self.substitute_json_plain(x))).collect()),
            _ => v.clone(),
        }
    }

    async fn run_local_with_shell(&self, cmd: &str, resolved_shell: &str, timeout_secs: u64) -> Result<i32, String> {
        let mut full_env = self.env.clone();
        for (k, v) in &self.params { full_env.entry(format!("PARAM_{k}")).or_insert_with(|| v.clone()); }
        run_streaming_local_with_shell(&self.state, &self.tenant_id, &self.build_id, &self.seq, &self.secrets, &self.step_name, &self.workdir, cmd, resolved_shell, &full_env, timeout_secs, &self.cancel).await
    }

    async fn run_remote_output(&self, cmd: &str, log_output: bool) -> Result<(i64, String), String> {
        let server = self.target_server.clone().ok_or("未指定异机目标（target_server / 目标机）")?;
        let server_id = self.state.mcp.resolve_server(&server).await?;
        // shortcut: MCP exec_command 单次返回最多 16KiB 且非流式；长构建建议在快捷命令里重定向到文件
        let v = self.state.mcp.call_tool("exec_command", json!({
            "serverId": server_id, "command": cmd.replace('\n', " "), "returnOutput": true
        }), 180).await?;
        let out = v.get("output").and_then(|o| o.as_str()).unwrap_or("").to_string();
        if log_output { for l in out.lines() { self.log("stdout", l).await; } }
        let code = v.get("exitCode").and_then(|c| c.as_i64()).unwrap_or(-1);
        Ok((code, out))
    }

    async fn run_remote_cmd(&self, cmd: &str) -> Result<i64, String> {
        Ok(self.run_remote_output(cmd, true).await?.0)
    }

    async fn run_shell_on_target(&self, target: &str, cmd: &str, shell_opt: Option<&str>) -> Result<i32, String> {
        if target == "agent" {
            if self.agent_security_mode.as_deref() == Some("plugin_only") {
                return Err("目标探针处于 plugin_only 安全模式，禁止执行任意 Shell 命令（请改用「探针插件 / 预授权动作」节点）".into());
            }
            let aid = self.resolved_agent_id.clone().ok_or("未解析到在线探针节点")?;
            let cmd = self.substitute_plain(cmd);
            for line in format_command_preview("agent", shell_opt, &cmd) {
                self.log("stdout", &line).await;
            }
            let res = self.state.agents.dispatch_task(
                &self.state.db, &self.tenant_id, &aid, &self.build_id, &self.step_name, &self.build_id,
                self.env.clone(), self.secrets.as_ref().clone(), 600,
                kunai_agent_proto::TaskKind::Shell { cmd, shell: shell_opt.map(str::to_string) },
                &self.cancel, None,
                |stream, line| { let c = self.clone(); async move { c.log(&stream, &line).await; } },
            ).await?;
            if let Some(err) = res.error.filter(|s| !s.is_empty()) {
                if res.exit_code != 0 { self.log("stderr", &err).await; }
            }
            return Ok(res.exit_code);
        }
        if target == "local" {
            let resolved_shell = crate::shell::resolve_local_shell(shell_opt, cmd);
            let cmd = if crate::shell::is_windows_shell(resolved_shell) {
                self.substitute_plain(cmd)
            } else {
                self.substitute(cmd)
            };
            for line in format_command_preview("local", Some(resolved_shell), &cmd) {
                self.log("stdout", &line).await;
            }
            return self.run_local_with_shell(&cmd, resolved_shell, 600).await;
        }
        let cmd = self.substitute(cmd);
        for line in format_command_preview(target, shell_opt, &cmd) {
            self.log("stdout", &line).await;
        }
        match target {
            "docker" => self.run_docker(&cmd).await,
            "remote" => {
                let code = self.run_remote_cmd(&cmd).await?;
                Ok(code as i32)
            }
            "ssh" => self.run_ssh(&cmd, 600).await,
            _ => Err(format!("未知 target: {target}")),
        }
    }

    async fn run_ssh(&self, cmd: &str, timeout_secs: u64) -> Result<i32, String> {
        let sid = self.target_server.clone().ok_or("SSH 执行需要在工作流里指定服务器")?;
        let conn = crate::ssh::load_server(&self.state, &self.tenant_id, &sid).await?;
        let ap = crate::ssh::make_askpass(&self.state, &conn)?;
        let remote_script = format!("{}cd {} && {}", remote_env_prelude(&self.env), crate::ssh::quote(&self.workdir), cmd);
        let script = crate::ssh::ssh_cmd(&ap.dir, &conn, &remote_script);
        let mut env = self.env.clone();
        env.extend(ap.env.clone());
        let mut secrets = self.secrets.as_ref().clone();
        secrets.push(conn.password.clone());
        run_streaming_local(&self.state, &self.tenant_id, &self.build_id, &self.seq, &secrets, &self.step_name,
            &self.state.cfg.data_dir.display().to_string(), &script, &env, timeout_secs, &self.cancel).await
    }

    async fn run_ssh_output(&self, cmd: &str) -> Result<(i64, String), String> {
        let sid = self.target_server.clone().ok_or("SSH 执行需要在工作流里指定服务器")?;
        // 带上 preflight 已选定的远端 PATH / JAVA_HOME（例如 mvn -version 需要 JAVA_HOME 才能运行）
        let full = format!("{}{}", remote_env_prelude(&self.env), cmd);
        let (code, out) = crate::ssh::exec_output(&self.state, &self.tenant_id, &sid, &full, 180).await?;
        Ok((code as i64, out))
    }

    async fn run_docker(&self, cmd: &str) -> Result<i32, String> {
        let check = Command::new("docker").arg("version").output().await;
        match check {
            Ok(o) if o.status.success() => {}
            _ => return Err("Docker 不可用：当前控制面机器未安装或未运行 Docker，无法提供容器隔离执行".into()),
        }
        let image = "ubuntu:24.04";
        let mut full_env = self.env.clone();
        let env_args: Vec<String> = full_env.iter_mut().flat_map(|(k, v)| { let kv = format!("{k}={v}"); vec!["-e".into(), kv] }).collect();
        let dcmd = format!("docker run --rm -v {}:/work -w /work {} {} bash -lc {}",
            shell_quote(&self.workdir), env_args.join(" "), shell_quote(image), shell_quote(cmd));
        run_streaming_local(&self.state, &self.tenant_id, &self.build_id, &self.seq, &self.secrets, &self.step_name, &self.workdir, &dcmd, &BTreeMap::new(), 900, &self.cancel).await
    }
}

fn redact_url_credentials(u: &str) -> String {
    if let Some((scheme, rest)) = u.split_once("://") {
        if let Some((_, host_part)) = rest.split_once('@') { return format!("{scheme}://***@{host_part}"); }
    }
    u.to_string()
}

fn format_exec_context(
    branch: &str,
    params: &BTreeMap<String, String>,
    env: &BTreeMap<String, String>,
    secret_keys: &std::collections::HashSet<String>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut param_parts = Vec::new();
    if !branch.is_empty() && !params.contains_key("BRANCH") {
        param_parts.push(format!("BRANCH={branch}"));
    }
    for (k, v) in params {
        let shown = if secret_keys.contains(k) { "***" } else { v.as_str() };
        param_parts.push(format!("{k}={shown}"));
    }
    if param_parts.is_empty() {
        lines.push("[上下文] 触发参数: （无）".to_string());
    } else {
        lines.push(format!("[上下文] 触发参数: {}", param_parts.join(", ")));
    }
    if !env.is_empty() {
        lines.push("[上下文] 环境变量:".to_string());
        for (k, v) in env {
            let shown = if secret_keys.contains(k) { "***" } else { v.as_str() };
            lines.push(format!("  {k}={shown}"));
        }
    }
    lines
}

fn format_command_preview(target: &str, shell_opt: Option<&str>, cmd: &str) -> Vec<String> {
    let sh = shell_opt.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
    let header = match sh {
        Some(s) => format!("[执行命令] ({target} · {s})"),
        None => format!("[执行命令] ({target})"),
    };
    let mut lines = vec![header];
    let mut iter = cmd.lines();
    if let Some(first) = iter.next() {
        lines.push(format!("$ {first}"));
        for rest in iter {
            lines.push(format!("  {rest}"));
        }
    }
    lines
}

fn shell_quote(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }

fn is_env_key(k: &str) -> bool {
    let mut cs = k.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_') && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn resolve_base_expr(e: &str, params: &BTreeMap<String, String>, env: &BTreeMap<String, String>, branch: &str) -> Option<String> {
    if e.eq_ignore_ascii_case("branch") {
        if let Some(v) = params.get(e).or_else(|| env.get(e)) { return Some(v.clone()); }
        if !branch.is_empty() { return Some(branch.to_string()); }
        return None;
    }
    let (ns, key) = e.split_once('.')?;
    let key = key.trim();
    let key = key.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(key);
    let key = key.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(key);
    match ns.trim() {
        "inputs" | "params" => {
            if let Some(v) = params.get(key).or_else(|| env.get(key)) { return Some(v.clone()); }
            if key.eq_ignore_ascii_case("branch") && !branch.is_empty() { return Some(branch.to_string()); }
            None
        }
        "env" => env.get(key).cloned(),
        // 凭据已在 run_build 中解密并放进 env，secrets.KEY 与 env.KEY 同源
        "secrets" => env.get(key).cloned(),
        "vars" => params.get(key).or_else(|| env.get(key)).cloned(),
        _ => None,
    }
}

fn glob_match(pat: &[char], text: &[char]) -> bool {
    let (mut p, mut t, mut star, mut mark) = (0usize, 0usize, None, 0usize);
    while t < text.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == text[t]) { p += 1; t += 1; }
        else if p < pat.len() && pat[p] == '*' { star = Some(p); p += 1; mark = t; }
        else if let Some(si) = star { p = si + 1; mark += 1; t = mark; }
        else { return false; }
    }
    while p < pat.len() && pat[p] == '*' { p += 1; }
    p == pat.len()
}

fn strip_prefix_glob(s: &str, pat: &str, longest: bool) -> String {
    let cs: Vec<char> = s.chars().collect();
    let pc: Vec<char> = pat.chars().collect();
    let mut ks: Vec<usize> = (0..=cs.len()).collect();
    if longest { ks.reverse(); }
    for k in ks {
        if glob_match(&pc, &cs[..k]) { return cs[k..].iter().collect(); }
    }
    s.to_string()
}

fn strip_suffix_glob(s: &str, pat: &str, longest: bool) -> String {
    let cs: Vec<char> = s.chars().collect();
    let pc: Vec<char> = pat.chars().collect();
    let mut ks: Vec<usize> = (0..=cs.len()).collect();
    if longest { ks.reverse(); }
    for k in ks {
        if glob_match(&pc, &cs[cs.len() - k..]) { return cs[..cs.len() - k].iter().collect(); }
    }
    s.to_string()
}

// 支持 ${变量#前缀} / ## / %后缀 / %% / 替换 / 子串 等 bash 风格字符串处理
fn apply_string_op(val: &str, op: &str) -> Option<String> {
    if let Some(rest) = op.strip_prefix("##") { return Some(strip_prefix_glob(val, rest, true)); }
    if let Some(rest) = op.strip_prefix('#') { return Some(strip_prefix_glob(val, rest, false)); }
    if let Some(rest) = op.strip_prefix("%%") { return Some(strip_suffix_glob(val, rest, true)); }
    if let Some(rest) = op.strip_prefix('%') { return Some(strip_suffix_glob(val, rest, false)); }
    if let Some(rest) = op.strip_prefix("//") {
        let (pat, rep) = rest.split_once('/').unwrap_or((rest, ""));
        return Some(val.replace(pat, rep));
    }
    if let Some(rest) = op.strip_prefix('/') {
        let (pat, rep) = rest.split_once('/').unwrap_or((rest, ""));
        return Some(val.replacen(pat, rep, 1));
    }
    if let Some(rest) = op.strip_prefix(':') {
        let mut parts = rest.splitn(2, ':');
        let off: usize = parts.next()?.trim().parse().ok()?;
        let cs: Vec<char> = val.chars().collect();
        let start = off.min(cs.len());
        let end = match parts.next() {
            Some(t) => (start + t.trim().parse::<usize>().ok()?).min(cs.len()),
            None => cs.len(),
        };
        return Some(cs[start..end].iter().collect());
    }
    None
}

/// 解析 `${ ... }` / `${{ ... }}` 内的单个表达式（inputs.X / params.X / env.X / secrets.X / vars.X / branch），未声明返回 None
fn resolve_expr(inner: &str, params: &BTreeMap<String, String>, env: &BTreeMap<String, String>, branch: &str) -> Option<String> {
    let e = inner.trim();
    if let Some(i) = e.find(|c: char| matches!(c, '#' | '%' | '/' | ':')) {
        let base = e[..i].trim();
        let op = &e[i..];
        let val = resolve_base_expr(base, params, env, branch)?;
        return apply_string_op(&val, op);
    }
    resolve_base_expr(e, params, env, branch)
}

fn is_platform_expr(inner: &str) -> bool {
    let e = inner.trim();
    if e.find(|c: char| matches!(c, '#' | '%' | '/' | ':')).is_some() { return false; }
    if e.eq_ignore_ascii_case("branch") { return true; }
    matches!(e.split_once('.').map(|(ns, _)| ns.trim()), Some("inputs" | "params" | "env" | "secrets" | "vars"))
}

/// 找出字符串里未定义（会被展开为空）的平台变量，用于给出拼写提示
fn undefined_platform_vars(s: &str, params: &BTreeMap<String, String>, env: &BTreeMap<String, String>, branch: &str) -> Vec<String> {
    let mut miss = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        let after = &rest[i + 2..];
        let (inner, next, double) = if let Some(r) = after.strip_prefix('{') {
            match r.find("}}") { Some(j) => (&r[..j], &r[j + 2..], true), None => break }
        } else {
            match after.find('}') { Some(j) => (&after[..j], &after[j + 1..], false), None => break }
        };
        if resolve_expr(inner, params, env, branch).is_none() && (double || is_platform_expr(inner)) {
            miss.push(format!("${{{}}}", inner.trim()));
        }
        rest = next;
    }
    miss
}

/// 展开命令里的 ${inputs.X} / ${params.X} / ${env.X} / ${secrets.X} / ${branch} 表达式，同时兼容旧的 ${{ ... }}
/// 单花括号里不认识的内容（如 ${branch#origin/}、${productType}、${HOME}）原样留给 shell；
/// 双花括号里未命中的表达式按 GitHub Actions 语义展开为空串（避免留给 shell 触发 bad substitution）
fn expand_expressions(s: &str, params: &BTreeMap<String, String>, env: &BTreeMap<String, String>, branch: &str) -> String {
    if !s.contains("${") { return s.to_string(); }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        if let Some(inner_rest) = after.strip_prefix('{') {
            if let Some(j) = inner_rest.find("}}") {
                let inner = &inner_rest[..j];
                if let Some(v) = resolve_expr(inner, params, env, branch) { out.push_str(&v); }
                rest = &inner_rest[j + 2..];
            } else {
                out.push_str(&rest[i..]);
                return out;
            }
        } else if let Some(j) = after.find('}') {
            let inner = &after[..j];
            if let Some(v) = resolve_expr(inner, params, env, branch) {
                out.push_str(&v);
                rest = &after[j + 1..];
            } else if is_platform_expr(inner) {
                rest = &after[j + 1..];
            } else {
                out.push_str("${");
                rest = after;
            }
        } else {
            out.push_str(&rest[i..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn with_env_prelude(script: &str, env: &BTreeMap<String, String>) -> String {
    let pre = crate::shell::build_env_prelude(env, "bash", cfg!(windows));
    if pre.is_empty() { script.to_string() } else { format!("{pre}{script}") }
}

// SSH 目标上的工具链选择：把 preflight 选中的远端 PATH / JAVA_HOME 写进远端命令前缀；
// 同时导出流水线环境变量与手动触发参数（self.env 已包含 params），使远端步骤也能读到 env / inputs
fn remote_env_prelude(env: &BTreeMap<String, String>) -> String {
    let mut pre = String::new();
    if let Some(bin) = env.get("KF_TOOLCHAIN_BIN").filter(|s| !s.is_empty()) {
        pre.push_str(&format!("export PATH={}:\"$PATH\"; ", crate::ssh::quote(bin)));
    }
    for (k, v) in env {
        if !is_env_key(k) || k == "PATH" || k == "KF_TOOLCHAIN_BIN" { continue; }
        pre.push_str(&format!("export {}={}; ", k, crate::ssh::quote(v)));
    }
    pre
}

async fn run_streaming_local(
    state: &Arc<AppState>, tenant_id: &str, build_id: &str, seq: &Arc<AtomicI64>, secrets: &[String],
    step_name: &str,
    workdir: &str, script: &str, env: &BTreeMap<String, String>, timeout_secs: u64, cancel: &Arc<AtomicBool>,
) -> Result<i32, String> {
    run_streaming_local_with_shell(state, tenant_id, build_id, seq, secrets, step_name, workdir, script, "bash", env, timeout_secs, cancel).await
}

async fn run_streaming_local_with_shell(
    state: &Arc<AppState>, tenant_id: &str, build_id: &str, seq: &Arc<AtomicI64>, secrets: &[String],
    step_name: &str,
    workdir: &str, script: &str, resolved_shell: &str, env: &BTreeMap<String, String>, timeout_secs: u64, cancel: &Arc<AtomicBool>,
) -> Result<i32, String> {
    let prelude = crate::shell::build_env_prelude(env, resolved_shell, cfg!(windows));
    let full_script = if prelude.is_empty() { script.to_string() } else { format!("{prelude}{script}") };
    let mut command = crate::shell::build_command(&full_script, resolved_shell);
    command.current_dir(workdir).envs(env.clone()).stdin(std::process::Stdio::null());
    if let Some(new_path) = crate::shell::build_child_path(env) {
        command.env("PATH", new_path);
    }
    crate::shell::configure_process_group(&mut command);
    let mut child = command
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true)
        .spawn().map_err(|e| format!("启动进程失败: {e}"))?;
    let mut proc_guard = crate::shell::attach_process_tree(&child);
    let out = child.stdout.take().ok_or("no stdout")?;
    let err = child.stderr.take().ok_or("no stderr")?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
    let tx_err = tx.clone();
    tokio::spawn(async move {
        let mut r = BufReader::new(out);
        let mut buf = Vec::new();
        while let Ok(n) = r.read_until(b'\n', &mut buf).await {
            if n == 0 { break; }
            let line = crate::shell::decode_line(&buf);
            buf.clear();
            if tx.send(("stdout".into(), line)).is_err() { break; }
        }
    });
    tokio::spawn(async move {
        let mut r = BufReader::new(err);
        let mut buf = Vec::new();
        while let Ok(n) = r.read_until(b'\n', &mut buf).await {
            if n == 0 { break; }
            let line = crate::shell::decode_line(&buf);
            buf.clear();
            if tx_err.send(("stderr".into(), line)).is_err() { break; }
        }
    });

    let start = Instant::now();
    let mut exited: Option<i32> = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            crate::shell::kill_process_tree(&mut child, &mut proc_guard).await;
            exited = None;
            break;
        }
        if start.elapsed() > Duration::from_secs(timeout_secs) {
            crate::shell::kill_process_tree(&mut child, &mut proc_guard).await;
            return Err(format!("命令超时（>{timeout_secs}s）"));
        }
        tokio::select! {
            m = rx.recv() => {
                if let Some((st, line)) = m {
                    let st = if st == "stderr" && line.trim_start().starts_with("Cloning into ") { "stdout" } else { st.as_str() };
                    let line = crypto::mask_secrets(&line, secrets);
                    let seq_val = seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let ts = db::now_ts();
                    let _ = sqlx::query("INSERT INTO build_log (id, tenant_id, build_id, seq, ts, stream, line, step_name) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
                        .bind(db::new_id()).bind(tenant_id).bind(build_id).bind(seq_val).bind(&ts).bind(st).bind(&line).bind(step_name)
                        .execute(&state.db).await;
                    let _ = state.log_tx.send(json!({ "build_id": build_id, "seq": seq_val, "ts": ts, "stream": st, "line": line, "step_name": step_name }).to_string());
                }
            }
            r = child.wait(), if exited.is_none() => {
                match r {
                    Ok(st) => exited = Some(st.code().unwrap_or(1)),
                    Err(e) => return Err(format!("进程等待失败: {e}")),
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
        }
        if exited.is_some() {
            // drain 剩余缓冲日志
            while let Ok(Some((st, line))) = tokio::time::timeout(Duration::from_millis(80), rx.recv()).await {
                let st = if st == "stderr" && line.trim_start().starts_with("Cloning into ") { "stdout" } else { st.as_str() };
                let line = crypto::mask_secrets(&line, secrets);
                let seq_val = seq.fetch_add(1, Ordering::Relaxed) + 1;
                let ts = db::now_ts();
                let _ = sqlx::query("INSERT INTO build_log (id, tenant_id, build_id, seq, ts, stream, line, step_name) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
                    .bind(db::new_id()).bind(tenant_id).bind(build_id).bind(seq_val).bind(&ts).bind(st).bind(&line).bind(step_name)
                    .execute(&state.db).await;
                let _ = state.log_tx.send(json!({ "build_id": build_id, "seq": seq_val, "ts": ts, "stream": st, "line": line, "step_name": step_name }).to_string());
            }
            break;
        }
    }
    if cancel.load(Ordering::Relaxed) { return Err("cancelled".into()); }
    Ok(exited.unwrap_or(1))
}

fn parse_major_of_version_line(line: &str, kind: &str) -> Option<String> {
    if kind == "jdk" {
        if let Some(q) = line.split('"').nth(1) {
            if let Some(r) = q.strip_prefix("1.") { return Some(r.split('.').next()?.to_string()); }
            return Some(q.split('.').next()?.to_string());
        }
    }
    for tok in line.split_whitespace() {
        let t = tok.trim_start_matches('v');
        if t.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
            return Some(t.split('.').next().unwrap_or(t).to_string());
        }
    }
    None
}

fn parse_maven_minor(line: &str) -> Option<String> {
    // "Apache Maven 3.9.9 ..." -> "3.9"
    let mut parts = line.split_whitespace();
    while let Some(p) = parts.next() {
        if p == "Maven" {
            let ver = parts.next()?;
            let nums: Vec<&str> = ver.split('.').collect();
            if nums.len() >= 2 { return Some(format!("{}.{}", nums[0], nums[1])); }
            return Some(ver.to_string());
        }
    }
    None
}

fn parse_go_version(line: &str) -> Option<String> {
    // "go version go1.24.4 darwin/arm64" -> "1.24.4"
    for tok in line.split_whitespace() {
        if let Some(v) = tok.strip_prefix("go") {
            if v.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) { return Some(v.to_string()); }
        }
    }
    None
}

async fn preflight_toolchain(ctx: &mut BCtx, toolchain: &Value) -> Result<(), String> {
    let empty = json!({});
    let tc = toolchain.get("toolchain").unwrap_or(&empty);
    let jdk = tc.get("jdk").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && *s != "system");
    let node = tc.get("node").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && *s != "system");
    let maven = tc.get("maven").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && *s != "system");
    let rust = tc.get("rust").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && *s != "system");
    let go = tc.get("go").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && *s != "system");
    let custom_wants: Vec<(String, String)> = tc.as_object().map(|o| o.iter()
        .filter(|(k, _)| !["jdk", "maven", "node", "rust", "go"].contains(&k.as_str()))
        .filter_map(|(k, v)| v.as_str().filter(|s| !s.is_empty() && *s != "system").map(|s| (k.clone(), s.to_string())))
        .collect()).unwrap_or_default();
    if jdk.is_none() && node.is_none() && maven.is_none() && rust.is_none() && go.is_none() && custom_wants.is_empty() { return Ok(()); }

    let target = if ctx.target_kind == "remote" { "remote" } else if ctx.target_kind == "ssh" { "ssh" } else if ctx.target_kind == "agent" { "agent" } else { "local" };
    let mut errs = Vec::new();
    if target == "agent" {
        let aid = ctx.resolved_agent_id.clone().ok_or("未解析到在线探针节点")?;
        let caps = ctx.state.agents.get_capabilities(&aid).await.ok_or("探针节点已离线")?;
        let is_win = caps.os.eq_ignore_ascii_case("windows");
        let sep = if is_win { ";" } else { ":" };
        let parent_dir = |p: &str| -> Option<String> {
            let trimmed = p.replace('\\', "/");
            let (dir, _) = trimmed.rsplit_once('/')?;
            if dir.is_empty() { None } else if is_win { Some(dir.replace('/', "\\")) } else { Some(dir.to_string()) }
        };
        let norm_ver = |tool: &str, v: &str, raw: &str| -> String {
            let trimmed = v.trim();
            if tool == "java" {
                if let Some(rest) = trimmed.strip_prefix("1.") { return rest.split('.').next().unwrap_or(trimmed).to_string(); }
                if let Some(major) = trimmed.split('.').next().filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())) {
                    return major.to_string();
                }
                if let Some(n) = crate::toolchain::version_from_raw("java", raw) { return n; }
            } else if tool == "node" {
                let s = trimmed.trim_start_matches('v');
                if let Some(major) = s.split('.').next().filter(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit())) {
                    return major.to_string();
                }
            } else if tool == "maven" {
                let parts: Vec<&str> = trimmed.split('.').collect();
                if parts.len() >= 2 && parts[0].chars().all(|c| c.is_ascii_digit()) && parts[1].chars().all(|c| c.is_ascii_digit()) {
                    return format!("{}.{}", parts[0], parts[1]);
                }
            }
            trimmed.to_string()
        };
        let mut wants: Vec<(String, &str)> = Vec::new();
        for (tool, want) in [("java", jdk), ("node", node), ("maven", maven), ("rust", rust), ("go", go)] {
            if let Some(w) = want { wants.push((tool.into(), w)); }
        }
        for (k, w) in &custom_wants { wants.push((k.clone(), w.as_str())); }
        for (tool, want) in wants {
            let mut matching: Vec<_> = caps.toolchains.iter().filter(|t| {
                if t.version == "?" { return false; }
                let tn = if t.tool == "jdk" { "java" } else { t.tool.as_str() };
                if tn != tool { return false; }
                let nv = norm_ver(&tool, &t.version, &t.raw);
                crate::toolchain::version_matches(&tool, want, &nv)
                    || crate::toolchain::version_matches(&tool, want, &t.version)
            }).collect();
            // 优先使用用户登记的自定义路径
            matching.sort_by_key(|t| if t.source == "custom" { 0 } else { 1 });
            if let Some(tc) = matching.first() {
                ctx.log("stdout", &format!("探针 preflight {tool} want={want} got={} -> {}", tc.version, tc.path)).await;
                if let Some(bin_dir) = parent_dir(&tc.path) {
                    if tool == "java" {
                        if let Some(home) = parent_dir(&bin_dir) { ctx.env.insert("JAVA_HOME".into(), home); }
                    }
                    let cur = ctx.env.get("KF_TOOLCHAIN_BIN").cloned().unwrap_or_default();
                    ctx.env.insert("KF_TOOLCHAIN_BIN".into(), if cur.is_empty() { bin_dir } else { format!("{bin_dir}{sep}{cur}") });
                }
            } else {
                ctx.log("stdout", &format!("探针 preflight {tool} want={want} 未找到匹配安装")).await;
                errs.push(format!("探针 {tool} 版本要求 {want}，未找到匹配安装"));
            }
        }
        if maven.is_some() && jdk.is_none() && !ctx.env.contains_key("JAVA_HOME") {
            let mut java_cands: Vec<_> = caps.toolchains.iter().filter(|t| {
                t.version != "?" && (t.tool == "java" || t.tool == "jdk")
            }).collect();
            java_cands.sort_by_key(|t| {
                if t.default { 0 } else if t.source == "custom" { 1 } else { 2 }
            });
            if let Some(jc) = java_cands.first() {
                if let Some(bin_dir) = parent_dir(&jc.path) {
                    if let Some(home) = parent_dir(&bin_dir) {
                        ctx.env.insert("JAVA_HOME".into(), home.clone());
                        let cur = ctx.env.get("KF_TOOLCHAIN_BIN").cloned().unwrap_or_default();
                        ctx.env.insert("KF_TOOLCHAIN_BIN".into(), if cur.is_empty() { bin_dir } else { format!("{bin_dir}{sep}{cur}") });
                        ctx.log("stdout", &format!("探针 preflight 为 Maven 自动注入 JAVA_HOME={home}")).await;
                    }
                }
            }
        }
    } else if target == "local" {
        let installs = crate::toolchain::detect_installs_cached(&ctx.state, &ctx.tenant_id, false).await;
        let sep = if cfg!(windows) { ";" } else { ":" };
        let mut wants: Vec<(String, &str)> = Vec::new();
        for (tool, want) in [("java", jdk), ("node", node), ("maven", maven), ("rust", rust), ("go", go)] {
            if let Some(w) = want { wants.push((tool.into(), w)); }
        }
        for (k, w) in &custom_wants { wants.push((k.clone(), w.as_str())); }
        for (tool, want) in wants {
            let mut matching: Vec<_> = installs.iter().filter(|i| {
                i.version != "?" && i.tool == tool && crate::toolchain::version_matches(&tool, want, &i.version)
            }).collect();
            matching.sort_by_key(|i| if i.source == "custom" { 0 } else if i.default { 1 } else { 2 });
            if let Some(inst) = matching.first() {
                ctx.log("stdout", &format!("preflight {tool} want={want} got={} -> {}", inst.version, inst.path)).await;
                let bin = Path::new(&inst.path);
                if let Some(bin_dir) = bin.parent() {
                    if tool == "java" {
                        if let Some(home) = bin_dir.parent() { ctx.env.insert("JAVA_HOME".into(), home.display().to_string()); }
                    }
                    let cur = ctx.env.get("KF_TOOLCHAIN_BIN").cloned().unwrap_or_default();
                    ctx.env.insert("KF_TOOLCHAIN_BIN".into(), if cur.is_empty() { bin_dir.display().to_string() } else { format!("{}{sep}{cur}", bin_dir.display()) });
                }
            } else {
                ctx.log("stdout", &format!("preflight {tool} want={want} 未找到匹配安装")).await;
                errs.push(format!("本机 {tool} 版本要求 {want}，未找到匹配安装"));
            }
        }
        if maven.is_some() && jdk.is_none() && !ctx.env.contains_key("JAVA_HOME") {
            let mut java_cands: Vec<_> = installs.iter().filter(|i| i.version != "?" && i.tool == "java").collect();
            java_cands.sort_by_key(|i| if i.default { 0 } else if i.source == "custom" { 1 } else { 2 });
            if let Some(jc) = java_cands.first() {
                if let Some(bin_dir) = Path::new(&jc.path).parent() {
                    if let Some(home) = bin_dir.parent() {
                        let hs = home.display().to_string();
                        ctx.env.insert("JAVA_HOME".into(), hs.clone());
                        let cur = ctx.env.get("KF_TOOLCHAIN_BIN").cloned().unwrap_or_default();
                        ctx.env.insert("KF_TOOLCHAIN_BIN".into(), if cur.is_empty() { bin_dir.display().to_string() } else { format!("{}{sep}{cur}", bin_dir.display()) });
                        ctx.log("stdout", &format!("preflight 为 Maven 自动注入 JAVA_HOME={hs}")).await;
                    }
                }
            }
        }
    } else {
        let remote_installs: Vec<crate::toolchain::Install> = if target == "ssh" {
            let sid = ctx.target_server.clone().unwrap_or_default();
            if sid.is_empty() { Vec::new() } else { crate::toolchain::detect_remote_installs(&ctx.state, &ctx.tenant_id, &sid).await.unwrap_or_default() }
        } else { Vec::new() };
        for (label, cmd, want, kind) in [
            ("JDK", "java -version", jdk, "jdk"),
            ("Node", "node -v", node, "node"),
            ("Maven", "mvn -version", maven, "maven"),
            ("Rust", "rustc --version", rust, "rust"),
            ("Go", "go version", go, "go"),
        ] {
            let Some(w) = want else { continue; };
            let mut cmd = cmd.to_string();
            if target == "ssh" {
                let tool = if kind == "jdk" { "java" } else { kind };
                if let Some(inst) = remote_installs.iter().find(|i| i.tool == tool && crate::toolchain::version_matches(tool, w, &i.version)) {
                    if let Some(dir) = Path::new(&inst.path).parent() {
                        cmd = format!("PATH={}:\"$PATH\" {}", crate::ssh::quote(&dir.display().to_string()), cmd);
                        // 命中后把该远端工具链注入后续 SSH 步骤（run_ssh 会写进远端命令前缀）
                        if kind == "jdk" {
                            if let Some(home) = dir.parent() { ctx.env.insert("JAVA_HOME".into(), home.display().to_string()); }
                        }
                        let cur = ctx.env.get("KF_TOOLCHAIN_BIN").cloned().unwrap_or_default();
                        ctx.env.insert("KF_TOOLCHAIN_BIN".into(), if cur.is_empty() { dir.display().to_string() } else { format!("{}:{}", dir.display(), cur) });
                    }
                }
            }
            let (_code, out) = if target == "ssh" { ctx.run_ssh_output(&cmd).await? } else { ctx.run_remote_output(&cmd, false).await? };
            let first = out.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
            let got = if kind == "maven" { parse_maven_minor(first) } else { parse_major_of_version_line(first, kind) };
            let ok = if kind == "rust" {
                let v = first.strip_prefix("rustc ").unwrap_or(first).split_whitespace().next().unwrap_or("");
                if w == "stable" { !v.is_empty() } else { v == w || v.starts_with(&format!("{w}.")) }
            } else if kind == "go" {
                parse_go_version(first).map(|v| v == w || v.starts_with(&format!("{w}."))).unwrap_or(false)
            } else {
                got.as_deref() == Some(w) || (kind == "maven" && w == "3.9" && got.as_deref() == Some("3.8"))
            };
            ctx.log("stdout", &format!("remote preflight {label} want={w} raw={}", first)).await;
            if !ok { errs.push(format!("远端 {label} 版本要求 {w}，实际未满足（探测到：{}）", if first.is_empty() { "未安装" } else { first })); }
        }
        if target == "ssh" {
            for (key, want) in &custom_wants {
                let ok = remote_installs.iter().any(|i| i.tool == *key && crate::toolchain::version_matches(key, want, &i.version));
                ctx.log("stdout", &format!("remote preflight 插件 {key} want={want} ok={ok}")).await;
                if !ok { errs.push(format!("远端插件 {key} 版本要求 {want}，未找到匹配安装")); }
            }
        }
    }
    if errs.is_empty() { Ok(()) } else { Err(errs.join("；")) }
}

pub fn spawn_build(state: Arc<AppState>, build_id: String) {
    tokio::spawn(async move {
        if let Err(e) = run_build(state.clone(), build_id.clone()).await {
            tracing::error!("run_build error: {e}");
            let _ = sqlx::query("UPDATE build SET status = 'failed', finished_at = $1 WHERE id = $2 AND status IN ('queued','running','waiting_approval')")
                .bind(db::now_ts()).bind(&build_id).execute(&state.db).await;
        }
    });
}

/// 服务重启后恢复被中断的构建：重新进入调度（已成功的步骤不重跑；待审批节点沿用库里已有的审批结果）
pub async fn recover_interrupted_builds(state: Arc<AppState>) {
    let rows = sqlx::query("SELECT id, status FROM build WHERE status IN ('queued','running','waiting_approval') ORDER BY started_at")
        .fetch_all(&state.db).await.unwrap_or_default();
    if !rows.is_empty() {
        tracing::info!("recovering {} interrupted build(s) after restart", rows.len());
        for r in rows.iter() {
            let id = db::col_str(r, "id");
            let _ = sqlx::query("INSERT INTO build_log (id, tenant_id, build_id, seq, ts, stream, line) SELECT $1, b.tenant_id, b.id, COALESCE((SELECT MAX(seq) FROM build_log WHERE build_id = b.id), 0) + 1, $2, 'stdout', '服务重启，自动恢复被中断的构建（已成功步骤不重跑）' FROM build b WHERE b.id = $3")
                .bind(db::new_id()).bind(db::now_ts()).bind(&id).execute(&state.db).await;
            spawn_build(state.clone(), id);
        }
    }
    // 恢复未结束 run 的调度循环，并清理孤立的源码缓存目录
    let mut active_ids = std::collections::HashSet::new();
    if let Ok(runs) = sqlx::query("SELECT id FROM workflow_run WHERE status NOT IN ('succeeded','failed','canceled')").fetch_all(&state.db).await {
        for r in &runs {
            let rid = db::col_str(r, "id");
            active_ids.insert(rid.clone());
            spawn_run_scheduler(state.clone(), rid);
        }
    }
    for r in &rows {
        active_ids.insert(format!("build-{}", db::col_str(r, "id")));
    }
    crate::source_cache::cleanup_orphaned(&state.cfg.data_dir, &active_ids).await;
}

pub async fn create_build(
    state: &Arc<AppState>, tenant_id: &str, pipeline_id: &str, project_id: &str,
    branch: &str, commit_sha: &str, trigger_by: &str, params: &Value,
    parent_build_id: Option<&str>, workdir_override: Option<String>, start_index: usize,
) -> sqlx::Result<String> {
    let id = db::new_id();
    let workdir = workdir_override.unwrap_or_else(|| state.cfg.data_dir.join("workspaces").join(&id).display().to_string());
    // 快照流水线/项目/执行位置名称，流水线或项目后续删除后历史构建仍可读
    let meta = sqlx::query("SELECT p.name AS pl_name, p.target_kind AS tk, pr.name AS pr_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1")
        .bind(pipeline_id).fetch_optional(&state.db).await.ok().flatten();
    let (pl_name, pr_name, tk) = meta.map(|r| (db::col_str(&r, "pl_name"), db::col_str(&r, "pr_name"), db::col_str(&r, "tk"))).unwrap_or_default();
    sqlx::query("INSERT INTO build (id, tenant_id, pipeline_id, project_id, commit_sha, branch, status, trigger_by, params_json, parent_build_id, workdir, steps_state, started_at, pipeline_name_snap, project_name_snap, target_kind_snap) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)")
        .bind(&id).bind(tenant_id).bind(pipeline_id).bind(project_id).bind(commit_sha).bind(branch)
        .bind("queued").bind(trigger_by).bind(params.to_string()).bind(parent_build_id).bind(&workdir).bind("[]").bind(db::now_ts())
        .bind(&pl_name).bind(&pr_name).bind(&tk)
        .execute(&state.db).await?;
    db::audit(&state.db, tenant_id, trigger_by, "build.trigger", "build", &id, "ok", &format!("pipeline={pipeline_id} branch={branch} start_index={start_index}")).await;
    Ok(id)
}

/// 创建一个 run 下的 job 构建：复用 create_build，再写入 run_id / job_key / job 级定义（步骤、工具链、环境、制品、执行位置）
pub async fn create_job_build(
    state: &Arc<AppState>, tenant_id: &str, pipeline_id: &str, project_id: &str,
    branch: &str, commit_sha: &str, trigger_by: &str, params: &Value,
    run_id: &str, job: &crate::workflow::WorkflowJob, target_kind: &str, target_server: &str,
) -> sqlx::Result<String> {
    let id = create_build(state, tenant_id, pipeline_id, project_id, branch, commit_sha, trigger_by, params, None, None, 0).await?;
    let jd = json!({
        "steps": job.steps, "toolchain": job.toolchain, "env": job.env, "artifacts": job.artifacts,
        "target_kind": target_kind, "target_server": target_server, "needs": job.needs,
        "checkout": job.checkout, "checkout_mode": job.checkout_mode
    });
    sqlx::query("UPDATE build SET run_id = $1, job_key = $2, job_name = $3, job_def_json = $4, target_kind_snap = $5 WHERE id = $6")
        .bind(run_id).bind(&job.key).bind(&job.name).bind(jd.to_string()).bind(target_kind).bind(&id)
        .execute(&state.db).await?;
    Ok(id)
}

/// 根据 run 下所有 job 的状态聚合 workflow_run 状态
pub async fn refresh_run_status(state: &Arc<AppState>, run_id: &str) {
    if run_id.is_empty() { return; }
    let rows = sqlx::query("SELECT status FROM build WHERE run_id = $1").bind(run_id).fetch_all(&state.db).await.unwrap_or_default();
    if rows.is_empty() { return; }
    let (mut running, mut failed, mut canceled) = (false, false, false);
    for r in &rows {
        match db::col_str(r, "status").as_str() {
            "queued" | "running" | "waiting_approval" => running = true,
            "failed" => failed = true,
            "canceled" => canceled = true,
            _ => {}
        }
    }
    let status = if running { "running" } else if failed { "failed" } else if canceled { "canceled" } else { "succeeded" };
    sqlx::query("UPDATE workflow_run SET status = $1, finished_at = CASE WHEN $1 = 'running' THEN finished_at ELSE $2 END WHERE id = $3")
        .bind(status).bind(db::now_ts()).bind(run_id).execute(&state.db).await.ok();
}

/// 按 `needs` 依赖调度 run 下的 job：全部上游成功才启动；上游失败则跳过下游；run 状态自动聚合
pub fn spawn_run_scheduler(state: Arc<AppState>, run_id: String) {
    tokio::spawn(async move { run_scheduler_loop(state, run_id).await; });
}

async fn run_scheduler_loop(state: Arc<AppState>, run_id: String) {
    let conc_row = sqlx::query("SELECT tenant_id, concurrency_mode, concurrency_key, status FROM workflow_run WHERE id = $1")
        .bind(&run_id).fetch_optional(&state.db).await.ok().flatten();
    let _conc_guard = if let Some(cr) = &conc_row {
        let mode = db::col_str(cr, "concurrency_mode");
        let key = db::col_str(cr, "concurrency_key");
        let tid = db::col_str(cr, "tenant_id");
        if mode == "queue_exclusive" && !key.is_empty() {
            let lock_arc = state.get_run_lock(&format!("{tid}:{key}")).await;
            let guard = lock_arc.lock_owned().await;
            let cur_st = sqlx::query("SELECT status FROM workflow_run WHERE id = $1")
                .bind(&run_id).fetch_optional(&state.db).await.ok().flatten()
                .map(|r| db::col_str(&r, "status")).unwrap_or_default();
            if cur_st == "canceled" {
                state.run_sources.cleanup(&run_id, &state.cfg.data_dir).await;
                return;
            }
            sqlx::query("UPDATE workflow_run SET status = 'running', started_at = $1 WHERE id = $2 AND status = 'queued'")
                .bind(db::now_ts()).bind(&run_id).execute(&state.db).await.ok();
            Some(guard)
        } else {
            None
        }
    } else {
        None
    };

    let mut started: std::collections::HashSet<String> = std::collections::HashSet::new();
    loop {
        let rows = sqlx::query("SELECT id, job_key, status, job_def_json FROM build WHERE run_id = $1")
            .bind(&run_id).fetch_all(&state.db).await.unwrap_or_default();
        if rows.is_empty() { return; }
        let status_of = |key: &str| -> String {
            rows.iter().find(|r| db::col_str(r, "job_key") == key).map(|r| db::col_str(r, "status")).unwrap_or_default()
        };
        let mut all_terminal = true;
        for r in &rows {
            let id = db::col_str(r, "id");
            let mut st = db::col_str(r, "status");
            if st == "queued" && !started.contains(&id) {
                let jd: Value = serde_json::from_str(&db::col_str(r, "job_def_json")).unwrap_or(json!({}));
                let needs: Vec<String> = serde_json::from_value(jd.get("needs").cloned().unwrap_or(json!([]))).unwrap_or_default();
                let mut upstream_failed = false;
                let mut all_ok = true;
                for n in &needs {
                    let up = status_of(n);
                    if up == "failed" || up == "canceled" || up == "skipped" { upstream_failed = true; all_ok = false; }
                    else if up != "succeeded" && up != "warning" { all_ok = false; }
                }
                if upstream_failed {
                    sqlx::query("UPDATE build SET status = 'skipped', finished_at = $1 WHERE id = $2 AND status = 'queued'")
                        .bind(db::now_ts()).bind(&id).execute(&state.db).await.ok();
                    let _ = sqlx::query("INSERT INTO build_log (id, tenant_id, build_id, seq, ts, stream, line) SELECT $1, b.tenant_id, b.id, COALESCE((SELECT MAX(seq) FROM build_log WHERE build_id = b.id), 0) + 1, $2, 'stdout', $3 FROM build b WHERE b.id = $4")
                        .bind(db::new_id()).bind(db::now_ts()).bind("上游任务失败/被取消，本任务跳过执行").bind(&id).execute(&state.db).await;
                    st = "skipped".into();
                } else if all_ok {
                    started.insert(id.clone());
                    spawn_build(state.clone(), id.clone());
                }
            }
            let is_final = matches!(st.as_str(), "succeeded" | "failed" | "canceled" | "warning" | "skipped");
            if !is_final { all_terminal = false; }
        }
        refresh_run_status(&state, &run_id).await;
        if all_terminal {
            state.run_sources.cleanup(&run_id, &state.cfg.data_dir).await;
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn prepare_server_source(
    ctx: &BCtx,
    cache_key: &str,
    repo_url: &str,
    local_dir: &str,
    branch: &str,
    git_cred_id: &str,
) -> Result<crate::source_cache::PreparedSource, String> {
    let repo_url = repo_url.to_string();
    let local_dir = local_dir.to_string();
    let branch = branch.to_string();
    let git_cred_id = git_cred_id.to_string();
    let (prepared, reused) = ctx.state.run_sources.ensure_source(
        cache_key,
        || async {
            ctx.log("stdout", "等待本轮工作流主服务端源码准备完成…").await;
        },
        || async {
            if !repo_url.is_empty() {
                let src_dir = crate::source_cache::run_source_root(&ctx.state.cfg.data_dir, cache_key).join("src");
                if src_dir.exists() {
                    let _ = tokio::fs::remove_dir_all(&src_dir).await;
                }
                if let Some(parent) = src_dir.parent() {
                    tokio::fs::create_dir_all(parent).await.map_err(|e| format!("创建源码缓存目录失败: {e}"))?;
                }
                let src_dir_shell = crate::ssh::msys_path(&src_dir.display().to_string());
                ctx.log("stdout", &format!(
                    "主服务端拉取源码（本轮工作流共享，只拉一次）：git clone --depth 1 --branch {} {} -> {}",
                    branch, redact_url_credentials(&repo_url), src_dir.display()
                )).await;
                let c = format!(
                    "git clone --depth 1 --branch {} -- {} {}",
                    shell_quote(&branch), shell_quote(&repo_url), shell_quote(&src_dir_shell)
                );
                let mut clone_env = crate::git_auth::plain_git_env();
                let mut ap_guard = None;
                let mut mask_secrets = ctx.secrets.as_ref().clone();
                if !git_cred_id.is_empty() {
                    if let Ok(tok) = decrypt_credential(&ctx.state, &ctx.tenant_id, &git_cred_id).await {
                        if let Ok(ap) = crate::git_auth::make_askpass(&tok) {
                            mask_secrets.push(tok);
                            clone_env = ap.env.clone();
                            ap_guard = Some(ap);
                        }
                    }
                }
                let code = run_streaming_local(
                    &ctx.state, &ctx.tenant_id, &ctx.build_id, &ctx.seq, &mask_secrets, "",
                    &ctx.state.cfg.data_dir.display().to_string(), &c, &clone_env, 180, &ctx.cancel,
                ).await?;
                drop(ap_guard);
                if code != 0 {
                    return Err(format!("git clone 失败 exit={code}（若为私有仓库请在项目里配置有效的 Git 访问令牌）"));
                }
                let (commit_sha, short_sha) = crate::source_cache::read_git_head(&src_dir).await;
                Ok(crate::source_cache::PreparedSource {
                    src_dir, commit_sha, short_sha, branch, is_git: true,
                })
            } else if !local_dir.is_empty() {
                let src_dir = PathBuf::from(&local_dir);
                let (commit_sha, short_sha) = crate::source_cache::read_git_head(&src_dir).await;
                ctx.log("stdout", &format!("准备本地源码快照（来源 {local_dir}）")).await;
                Ok(crate::source_cache::PreparedSource {
                    src_dir, commit_sha, short_sha, branch, is_git: false,
                })
            } else {
                Err("项目未配置 Git 仓库或本地源码目录".into())
            }
        },
    ).await?;

    if reused {
        let info = if !prepared.short_sha.is_empty() {
            format!("commit {}", prepared.short_sha)
        } else {
            prepared.src_dir.display().to_string()
        };
        ctx.log("stdout", &format!("复用本轮工作流主服务端源码快照（{info}，免重复拉取）")).await;
    }
    Ok(prepared)
}

pub fn format_bytes(size: u64) -> String {
    if size < 1024 {
        format!("{size} B")
    } else if size < 1024 * 1024 {
        format!("{:.1} KB", size as f64 / 1024.0)
    } else {
        format!("{:.2} MB", size as f64 / (1024.0 * 1024.0))
    }
}

async fn ensure_run_tarball(ctx: &BCtx, cache_key: &str) -> Result<PathBuf, String> {
    let tar_dest = crate::source_cache::run_source_root(&ctx.state.cfg.data_dir, cache_key).join("source.tar.gz");
    let (tar_path, size, reused) = ctx.state.run_sources.ensure_tarball(cache_key, tar_dest).await?;
    let sz_text = format_bytes(size);
    if reused {
        ctx.log("stdout", &format!("复用本轮工作流共享源码包 source.tar.gz（{sz_text}）")).await;
    } else {
        ctx.log("stdout", &format!("已打包本轮工作流共享源码包 source.tar.gz（{sz_text}）")).await;
    }
    Ok(tar_path)
}

async fn run_ssh_git_clone(
    ctx: &BCtx,
    sid: &str,
    rwd: &str,
    repo_url: &str,
    branch: &str,
    git_token: Option<&str>,
) -> Result<(), String> {
    let conn = crate::ssh::load_server(&ctx.state, &ctx.tenant_id, sid).await?;
    let ap = crate::ssh::make_askpass(&ctx.state, &conn)?;
    let clone_part = format!(
        "rm -rf {rwd} && mkdir -p \"$(dirname {rwd})\" && git clone --depth 1 --branch {branch} -- {repo} {rwd}",
        rwd = crate::ssh::quote(rwd),
        branch = crate::ssh::quote(branch),
        repo = crate::ssh::quote(repo_url),
    );
    let mut env = ctx.env.clone();
    env.extend(ap.env.clone());
    let mut secrets = ctx.secrets.as_ref().clone();
    secrets.push(conn.password.clone());
    let remote_script = if let Some(tok) = git_token.filter(|s| !s.is_empty()) {
        secrets.push(tok.to_string());
        let user = crate::git_auth::username_for_token(tok);
        format!(
            "_kf_tmp=$(mktemp -d); trap 'rm -rf \"$_kf_tmp\"' EXIT; printf '#!/bin/sh\\ncase \"$1\" in *Username*|*username*) printf \"%%s\\\\n\" \"$KF_GIT_USER\";; *) printf \"%%s\\\\n\" \"$KF_GIT_TOKEN\";; esac\\n' > \"$_kf_tmp/askpass.sh\"; chmod 700 \"$_kf_tmp/askpass.sh\"; export GIT_ASKPASS=\"$_kf_tmp/askpass.sh\" GIT_TERMINAL_PROMPT=0 KF_GIT_USER={} KF_GIT_TOKEN={}; {clone_part}",
            crate::ssh::quote(&user),
            crate::ssh::quote(tok),
        )
    } else {
        format!("export GIT_TERMINAL_PROMPT=0; {clone_part}")
    };
    let script = crate::ssh::ssh_cmd(&ap.dir, &conn, &remote_script);
    let code = run_streaming_local(
        &ctx.state, &ctx.tenant_id, &ctx.build_id, &ctx.seq, &secrets, "",
        &ctx.state.cfg.data_dir.display().to_string(), &script, &env, 180, &ctx.cancel,
    ).await?;
    if code != 0 {
        return Err(format!("SSH 节点直接 git clone 失败 exit={code}"));
    }
    Ok(())
}

pub async fn run_build(state: Arc<AppState>, build_id: String) -> Result<(), String> {
    let _permit = state.sem.acquire().await.map_err(|e| e.to_string())?;
    let row = sqlx::query("SELECT b.*, p.steps_json, p.toolchain_json, p.env_json, p.artifacts_json, p.target_kind, p.target_server, p.repo_workflow_path, pr.repo_url, pr.git_cred_id, pr.local_dir, pr.default_branch, pr.checkout_mode FROM build b JOIN pipeline p ON p.id = b.pipeline_id JOIN project pr ON pr.id = b.project_id WHERE b.id = $1")
        .bind(&build_id).fetch_one(&state.db).await.map_err(|e| e.to_string())?;
    let get_s = |c: &str| db::col_str(&row, c);
    let local_workdir = get_s("workdir");
    let tenant_id = get_s("tenant_id");
    let job_def_json = get_s("job_def_json");
    let job_def: Value = if job_def_json.trim().is_empty() { json!({}) } else { serde_json::from_str(&job_def_json).unwrap_or(json!({})) };
    let mut pipeline_steps: Vec<Step> = serde_json::from_str(&get_s("steps_json")).unwrap_or_default();
    let mut target_kind = get_s("target_kind");
    let mut target_server = if get_s("target_server").is_empty() { None } else { Some(get_s("target_server")) };
    if !job_def_json.trim().is_empty() {
        if let Some(steps) = job_def.get("steps").cloned() {
            if let Ok(v) = serde_json::from_value::<Vec<Step>>(steps) { pipeline_steps = v; }
        }
        if let Some(t) = job_def.get("target_kind").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { target_kind = t.to_string(); }
        if job_def.get("target_kind").is_some() {
            let ts = job_def.get("target_server").and_then(|v| v.as_str()).unwrap_or("");
            target_server = if ts.is_empty() { None } else { Some(ts.to_string()) };
        }
    }
    let params: BTreeMap<String, String> = serde_json::from_str(&get_s("params_json")).unwrap_or_default();
    let mut env_raw: HashMap<String, String> = serde_json::from_str(&get_s("env_json")).unwrap_or_default();
    // 若用户通过手动参数指定了同名环境变量，允许覆盖
    for (k, v) in &params { env_raw.insert(k.clone(), v.clone()); }
    if !job_def_json.trim().is_empty() {
        if let Some(e) = job_def.get("env").and_then(|v| v.as_object()) {
            env_raw = serde_json::from_value(Value::Object(e.clone())).unwrap_or_default();
            for (k, v) in &params { env_raw.insert(k.clone(), v.clone()); }
        }
    }

    let cancel = Arc::new(AtomicBool::new(false));
    state.cancel.lock().await.insert(build_id.clone(), cancel.clone());

    let mut env = BTreeMap::new();
    let mut secrets = Vec::new();
    let mut secret_keys = std::collections::HashSet::new();
    for (k, v) in &env_raw {
        if let Some(cid) = v.strip_prefix("cred:") {
            match decrypt_credential(&state, &tenant_id, cid).await {
                Ok(plain) => { secrets.push(plain.clone()); secret_keys.insert(k.clone()); env.insert(k.clone(), plain); }
                Err(e) => tracing::warn!("credential {k} resolve failed: {e}"),
            }
        } else { env.insert(k.clone(), v.clone()); }
    }

    let build_branch = { let b = get_s("branch"); if b.is_empty() { get_s("default_branch") } else { b } };
    // 暴露给 shell（含远端/SSH/Docker），让 `${branch#origin/}` 等 bash 字符串截断可直接用；不覆盖用户同名变量
    if !build_branch.is_empty() {
        env.entry("branch".into()).or_insert_with(|| build_branch.clone());
        env.entry("BRANCH".into()).or_insert_with(|| build_branch.clone());
    }

    let start_seq: i64 = sqlx::query("SELECT COALESCE(MAX(seq), 0) AS max_seq FROM build_log WHERE build_id = $1").bind(&build_id).fetch_one(&state.db).await.map(|r| db::col_i64(&r, "max_seq")).unwrap_or(0);
    let mut ctx = BCtx {
        state: state.clone(), tenant_id: tenant_id.clone(), build_id: build_id.clone(), seq: Arc::new(AtomicI64::new(start_seq)), secrets: Arc::new(secrets),
        secret_keys: Arc::new(secret_keys),
        workdir: get_s("workdir"), local_workdir: get_s("workdir"), env, params: params.clone(),
        branch: build_branch,
        cancel: cancel.clone(), target_kind: target_kind.clone(), target_server,
        step_name: String::new(),
        resolved_agent_id: None, agent_os: None, agent_security_mode: None,
    };

    // 恢复重跑起点：若 steps_state 里已有前置成功步骤则从其之后继续
    let prior_states: Vec<StepState> = serde_json::from_str(&get_s("steps_state")).unwrap_or_default();
    sqlx::query("UPDATE build SET status = $1, steps_state = '[]' WHERE id = $2")
        .bind("running").bind(&build_id).execute(&state.db).await.ok();

    let mut done: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut status_by_idx: HashMap<usize, String> = HashMap::new();
    let mut states_map: BTreeMap<usize, StepState> = BTreeMap::new();
    let start_index = prior_states.iter().filter(|s| s.status == "succeeded" || s.status == "warning").count();
    let mut artifact_patterns: Vec<String> = if !job_def_json.trim().is_empty() && job_def.get("artifacts").is_some() {
        serde_json::from_value(job_def.get("artifacts").cloned().unwrap_or(json!([]))).unwrap_or_default()
    } else { serde_json::from_str(&get_s("artifacts_json")).unwrap_or_default() };
    let mut toolchain_cfg: Value = if !job_def_json.trim().is_empty() && job_def.get("toolchain").is_some() {
        job_def.get("toolchain").cloned().unwrap_or(json!({}))
    } else { serde_json::from_str(&get_s("toolchain_json")).unwrap_or(json!({})) };
    let mut ssh_ctx: Option<(String, String)> = None;
    let mut agent_id_ctx: Option<String> = None;
    // 是否需要代码工作区：job 级 checkout 显式指定优先；否则按步骤类型自动判断（只有需要工作区文件的步骤才拉代码）；读仓库 YAML 的兜底路径必须拉
    let job_checkout = job_def.get("checkout").and_then(|v| v.as_bool());
    let job_cm = job_def
        .get("checkout_mode")
        .and_then(|v| v.as_str())
        .and_then(|s| crate::workflow::normalize_checkout_mode_opt(Some(s)));
    let proj_cm = crate::workflow::normalize_checkout_mode_opt(Some(&get_s("checkout_mode")));
    let checkout_mode = job_cm.or(proj_cm).unwrap_or_else(|| "server".to_string());
    let run_id_for_cache = get_s("run_id");
    let source_cache_key = if !run_id_for_cache.is_empty() {
        run_id_for_cache.clone()
    } else {
        format!("build-{build_id}")
    };
    let repo_wf_driven = job_def_json.trim().is_empty() && !get_s("repo_workflow_path").trim().is_empty();
    let need_code = repo_wf_driven || job_checkout.unwrap_or_else(|| pipeline_steps.iter().any(|s| step_needs_code(&s.kind)));
    let mut server_src_dir: Option<PathBuf> = None;
    let run_result: Result<(), String> = async {
        // 0. 若目标为探针节点（agent），先解析在线节点并锁定本轮构建使用的 agent
        if ctx.target_kind == "agent" {
            let selector = ctx.target_server.clone().unwrap_or_default();
            let has_shell = pipeline_steps.iter().any(|s| matches!(s.kind.as_str(), "shell" | "deploy"));
            let resolved = state.agents.resolve_agent(
                &state.db, &tenant_id, &selector, has_shell,
                |msg| { let c = ctx.clone(); async move { c.log("stdout", &msg).await; } },
            ).await?;
            ctx.resolved_agent_id = Some(resolved.id.clone());
            ctx.agent_os = Some(resolved.os.clone());
            ctx.agent_security_mode = Some(resolved.security_mode.as_str().to_string());
            agent_id_ctx = Some(resolved.id.clone());
            ctx.log("stdout", &format!(
                "已调度到探针节点「{}」（{}/{}，安全模式：{}）",
                resolved.name, resolved.os, resolved.arch, resolved.security_mode.as_str()
            )).await;
        }
        // 1. 代码准备：需要代码的 job 才分配工作区并拉取；其余用共享空目录当 cwd，不建工作区
        if need_code {
            if ctx.workdir.starts_with(&state.cfg.data_dir.display().to_string()) {
                tokio::fs::create_dir_all(&ctx.workdir).await.map_err(|e| e.to_string())?;
            }
        } else {
            let empty_cwd = state.cfg.data_dir.join("tmp-empty-cwd");
            tokio::fs::create_dir_all(&empty_cwd).await.map_err(|e| e.to_string())?;
            ctx.workdir = empty_cwd.display().to_string();
            ctx.log("stdout", "当前任务无需拉取代码，跳过 git clone").await;
        }
        let is_fresh_workdir = Path::new(&ctx.workdir).read_dir().map(|mut i| i.next().is_none()).unwrap_or(true);
        let repo_url = get_s("repo_url");
        let local_dir = get_s("local_dir");
        let branch = ctx.branch.clone();
        let git_cred_id = get_s("git_cred_id");
        let has_repo = !repo_url.is_empty();
        let has_local = !local_dir.is_empty();
        let use_node_pull = checkout_mode == "node" && has_repo && matches!(ctx.target_kind.as_str(), "agent" | "ssh");
        let need_server_source = (has_repo || has_local) && ctx.target_kind != "remote" && (!use_node_pull || repo_wf_driven);

        if need_code && start_index == 0 && is_fresh_workdir {
            if need_server_source {
                let prepared = prepare_server_source(&ctx, &source_cache_key, &repo_url, &local_dir, &branch, &git_cred_id).await?;
                if !prepared.branch.is_empty() {
                    ctx.env.entry("GIT_BRANCH".into()).or_insert_with(|| prepared.branch.clone());
                }
                if !prepared.commit_sha.is_empty() {
                    ctx.env.entry("GIT_COMMIT".into()).or_insert_with(|| prepared.commit_sha.clone());
                    if !prepared.short_sha.is_empty() {
                        ctx.env.entry("GIT_SHORT_SHA".into()).or_insert_with(|| prepared.short_sha.clone());
                    }
                    let _ = sqlx::query("UPDATE build SET commit_sha = $1 WHERE id = $2 AND (commit_sha IS NULL OR commit_sha = '')")
                        .bind(&prepared.commit_sha).bind(&build_id).execute(&state.db).await;
                }
                server_src_dir = Some(prepared.src_dir.clone());

                match ctx.target_kind.as_str() {
                    "local" | "docker" => {
                        let src_clone = prepared.src_dir.clone();
                        let dst_clone = PathBuf::from(&ctx.workdir);
                        let exclude_build_dirs = !prepared.is_git;
                        ctx.log("stdout", &format!("复制源码快照到构建工作区 -> {}", ctx.workdir)).await;
                        tokio::task::spawn_blocking(move || crate::source_cache::copy_dir_all(&src_clone, &dst_clone, exclude_build_dirs))
                            .await.map_err(|e| format!("复制源码线程失败: {e}"))??;
                    }
                    "agent" if !use_node_pull => {
                        if checkout_mode == "node" && !has_repo {
                            ctx.log("stdout", "项目为本地目录源码，自动由主服务端打包下发").await;
                        }
                        let aid = ctx.resolved_agent_id.clone().ok_or("未解析到在线探针节点")?;
                        let tar_path = ensure_run_tarball(&ctx, &source_cache_key).await?;
                        let tid = db::new_id();
                        let task_token = state.agents.grant_source_download_shared(&tid, tar_path).await;
                        ctx.log("stdout", "源码拉取模式：主服务端下发（通知探针拉取共享源码包）").await;
                        let res = state.agents.dispatch_task(
                            &state.db, &tenant_id, &aid, &build_id, "fetch-source", &build_id,
                            BTreeMap::new(), vec![], 300,
                            kunai_agent_proto::TaskKind::FetchSource {
                                download_url: format!("/api/agent/tasks/{tid}/source.tar.gz"),
                                task_token: task_token.clone(),
                            },
                            &cancel, Some(tid),
                            |stream, line| { let c = ctx.clone(); async move { c.log(&stream, &line).await; } },
                        ).await;
                        state.agents.revoke_transfer(&task_token).await;
                        let res = res?;
                        if res.exit_code != 0 {
                            return Err(format!("探针拉取源码包失败: {}", res.error.unwrap_or_else(|| format!("exit={}", res.exit_code))));
                        }
                    }
                    "ssh" if !use_node_pull => {
                        let sid = ctx.target_server.clone().ok_or("执行位置为 SSH 服务器，但工作流未指定服务器")?;
                        let tar_path = ensure_run_tarball(&ctx, &source_cache_key).await?;
                        let conn = crate::ssh::load_server(&state, &tenant_id, &sid).await?;
                        let base = if conn.remote_dir.trim().is_empty() { "/tmp".to_string() } else { conn.remote_dir.trim_end_matches('/').to_string() };
                        let rwd = format!("{base}/kunai-flow-builds/{build_id}");
                        ctx.log("stdout", &format!("主服务端下发源码包到 SSH 服务器 {}@{}:{} -> {}", conn.username, conn.host, conn.port, rwd)).await;
                        crate::ssh::push_tar_gz(&state, &tenant_id, &sid, &tar_path, &rwd).await?;
                        ctx.workdir = rwd.clone();
                        ssh_ctx = Some((sid, rwd));
                    }
                    _ => {}
                }
            }

            if use_node_pull {
                let git_token = if !git_cred_id.is_empty() { decrypt_credential(&state, &tenant_id, &git_cred_id).await.ok() } else { None };
                match ctx.target_kind.as_str() {
                    "agent" => {
                        let aid = ctx.resolved_agent_id.clone().ok_or("未解析到在线探针节点")?;
                        let secrets_vec = git_token.iter().cloned().collect::<Vec<_>>();
                        ctx.log("stdout", &format!("源码拉取模式：节点层自拉（通知探针拉取 {} ({})）", redact_url_credentials(&repo_url), branch)).await;
                        let res = state.agents.dispatch_task(
                            &state.db, &tenant_id, &aid, &build_id, "git-checkout", &build_id,
                            BTreeMap::new(), secrets_vec, 180,
                            kunai_agent_proto::TaskKind::GitCheckout { repo_url: repo_url.clone(), branch: branch.clone(), git_token },
                            &cancel, None,
                            |stream, line| { let c = ctx.clone(); async move { c.log(&stream, &line).await; } },
                        ).await?;
                        if res.exit_code != 0 {
                            return Err(format!("探针 git clone 失败: {}", res.error.unwrap_or_else(|| format!("exit={}", res.exit_code))));
                        }
                    }
                    "ssh" => {
                        let sid = ctx.target_server.clone().ok_or("执行位置为 SSH 服务器，但工作流未指定服务器")?;
                        let conn = crate::ssh::load_server(&state, &tenant_id, &sid).await?;
                        let base = if conn.remote_dir.trim().is_empty() { "/tmp".to_string() } else { conn.remote_dir.trim_end_matches('/').to_string() };
                        let rwd = format!("{base}/kunai-flow-builds/{build_id}");
                        ctx.log("stdout", &format!("源码拉取模式：节点层自拉（SSH 服务器 {}@{}:{} 直接 git clone {} ({}) -> {}）", conn.username, conn.host, conn.port, redact_url_credentials(&repo_url), branch, rwd)).await;
                        run_ssh_git_clone(&ctx, &sid, &rwd, &repo_url, &branch, git_token.as_deref()).await?;
                        ctx.workdir = rwd.clone();
                        ssh_ctx = Some((sid, rwd));
                    }
                    _ => {}
                }
            }
        }
        if ctx.target_kind == "remote" {
            if let Some(srv) = &ctx.target_server {
                let dir = get_s("local_dir");
                if !dir.is_empty() { ctx.workdir = dir.clone(); ctx.log("stdout", &format!("远端工作目录 {dir} on {srv}")).await; }
            }
        }

        // 1.5 若绑定了仓库内 YAML 工作流文件，从本次拉取的代码里读取最新定义
        let repo_wf = get_s("repo_workflow_path");
        if job_def_json.trim().is_empty() && !repo_wf.trim().is_empty() {
            let clean = repo_wf.trim().trim_start_matches('/');
            if clean.contains("..") { return Err("仓库工作流路径不允许包含 ..".into()); }
            let p = server_src_dir.as_deref().unwrap_or_else(|| Path::new(&local_workdir)).join(clean);
            let content = tokio::fs::read_to_string(&p).await.map_err(|e| format!("读取仓库工作流文件 {clean} 失败: {e}"))?;
            let spec = crate::workflow::yaml_to_spec(&content).map_err(|e| format!("仓库工作流 YAML 解析失败 ({clean}): {e}"))?;
            let steps: Vec<Step> = serde_json::from_value(spec.get("steps").cloned().unwrap_or(json!([]))).map_err(|e| format!("工作流步骤格式错误: {e}"))?;
            ctx.log("stdout", &format!("从仓库文件 {} 动态加载工作流定义（{} 个步骤）", clean, steps.len())).await;
            pipeline_steps = steps;
            if let Some(a) = spec.get("artifacts").and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok()).filter(|a| !a.is_empty()) {
                artifact_patterns = a;
            }
            if let Some(tc) = spec.get("toolchain").and_then(|v| v.as_object()).filter(|o| !o.is_empty()) {
                toolchain_cfg = Value::Object(tc.clone());
            }
        }
        let graph = crate::dag::validate_graph(&pipeline_steps).map_err(|e| format!("工作流图校验失败: {e}"))?;
        let _ = sqlx::query("UPDATE build SET resolved_steps_json = $1 WHERE id = $2").bind(serde_json::to_string(&pipeline_steps).unwrap_or_default()).bind(&build_id).execute(&state.db).await;

        // 2. 环境插件 preflight
        if let Err(e) = preflight_toolchain(&mut ctx, &json!({ "toolchain": toolchain_cfg.clone() })).await {
            ctx.log("stderr", &format!("环境插件检查未通过: {e}")).await;
            return Err(format!("环境插件检查未通过: {e}"));
        }
        ctx.log_exec_context().await;

        // 3. DAG 拓扑调度：就绪节点并发执行，支持并行分叉、汇合、if 条件分支、跳过与审批
        for (pos, ps) in prior_states.iter().enumerate() {
            let idx = ps.index.unwrap_or(pos);
            if idx < pipeline_steps.len() && (ps.status == "succeeded" || ps.status == "warning") {
                done.insert(idx);
                status_by_idx.insert(idx, ps.status.clone());
                states_map.insert(idx, StepState { index: Some(idx), ..ps.clone() });
            }
        }
        persist_steps_state(&state, &build_id, &states_map).await;

        while done.len() < pipeline_steps.len() {
            if ctx.cancelled() {
                for i in 0..pipeline_steps.len() {
                    if !done.contains(&i) {
                        states_map.insert(i, StepState { index: Some(i), name: pipeline_steps[i].name.clone(), kind: pipeline_steps[i].kind.clone(), status: "canceled".into(), duration_ms: 0, exit_code: -1 });
                    }
                }
                persist_steps_state(&state, &build_id, &states_map).await;
                return Err("cancelled".into());
            }

            let mut to_skip: Vec<(usize, &str)> = Vec::new();
            let mut ready: Vec<usize> = Vec::new();
            for &i in &graph.topo_order {
                if done.contains(&i) { continue; }
                if !graph.preds[i].iter().all(|p| done.contains(p)) { continue; }
                let upstream_failed = graph.preds[i].iter().any(|p| matches!(status_by_idx.get(p).map(String::as_str), Some("failed") | Some("canceled")));
                let cond = pipeline_steps[i].if_expr.clone().unwrap_or_default();
                let has_always = cond.contains("always()");
                if upstream_failed && !has_always {
                    to_skip.push((i, "上游存在失败节点"));
                    continue;
                }
                if !cond.trim().is_empty() {
                    let ok = crate::dag::eval_condition(&cond, &params, &get_s("branch"), upstream_failed)
                        .map_err(|e| format!("步骤「{}」条件表达式错误: {e}", pipeline_steps[i].name))?;
                    if !ok { to_skip.push((i, "条件不满足")); continue; }
                }
                ready.push(i);
            }
            for &(i, why) in &to_skip {
                ctx.log("stdout", &format!("跳过步骤「{}」（{}）", pipeline_steps[i].name, why)).await;
                states_map.insert(i, StepState { index: Some(i), name: pipeline_steps[i].name.clone(), kind: pipeline_steps[i].kind.clone(), status: "skipped".into(), duration_ms: 0, exit_code: 0 });
                done.insert(i);
                status_by_idx.insert(i, "skipped".into());
            }
            if !to_skip.is_empty() { persist_steps_state(&state, &build_id, &states_map).await; }

            if ready.is_empty() {
                if done.len() >= pipeline_steps.len() { break; }
                continue;
            }

            // 标记运行中状态并落库（前端图实时显示转圈节点）
            for &i in &ready {
                states_map.insert(i, StepState { index: Some(i), name: pipeline_steps[i].name.clone(), kind: pipeline_steps[i].kind.clone(), status: "running".into(), duration_ms: 0, exit_code: 0 });
            }
            sqlx::query("UPDATE build SET status = 'running', steps_state = $1 WHERE id = $2").bind(serde_json::to_string(&states_map.values().cloned().collect::<Vec<_>>()).unwrap_or_default()).bind(&build_id).execute(&state.db).await.ok();

            let outcomes = futures::future::join_all(ready.iter().map(|&i| {
                let mut ctx = ctx.clone();
                ctx.step_name = pipeline_steps[i].name.clone();
                let stp = pipeline_steps[i].clone();
                async move { (i, run_with_policy(&ctx, &stp, i).await) }
            })).await;

            for (i, (st, dur, code, err_msg)) in outcomes {
                if st != "succeeded" && st != "warning" { ctx.log("stderr", &format!("[{}] {} {}", pipeline_steps[i].name, st, err_msg)).await; }
                states_map.insert(i, StepState { index: Some(i), name: pipeline_steps[i].name.clone(), kind: pipeline_steps[i].kind.clone(), status: st.clone(), duration_ms: dur, exit_code: code });
                done.insert(i);
                status_by_idx.insert(i, st);
            }
            persist_steps_state(&state, &build_id, &states_map).await;
        }

        if ctx.cancelled() { return Err("cancelled".into()); }
        let has_failed = status_by_idx.values().any(|s| s == "failed");
        if has_failed {
            let failed_names: Vec<&str> = status_by_idx.iter().filter(|(_, v)| v.as_str() == "failed").map(|(i, _)| pipeline_steps[*i].name.as_str()).collect();
            return Err(format!("以下步骤执行失败：{}", failed_names.join("、")));
        }
        Ok(())
    }.await;

    // SSH 服务器构建：先把构建目录/产物同步回本地工作区
    if let Some((sid, rwd)) = &ssh_ctx {
        if !artifact_patterns.is_empty() {
            if let Err(e) = crate::ssh::sync_dir(&state, &tenant_id, sid, &local_workdir, rwd, false).await {
                ctx.log("stderr", &format!("同步服务器构建产物回本地失败: {e}")).await;
            }
        }
    }
    // 探针节点构建：按 artifact_patterns 把产物从探针拉回本地工作区再归档
    if need_code && !artifact_patterns.is_empty() {
        if let Some(aid) = &agent_id_ctx {
            let _ = tokio::fs::create_dir_all(&local_workdir).await;
            let tid = db::new_id();
            let task_token = state.agents.grant_files_upload(&tid, PathBuf::from(&local_workdir)).await;
            let res = state.agents.dispatch_task(
                &state.db, &tenant_id, aid, &build_id, "collect-artifacts", &build_id,
                BTreeMap::new(), vec![], 300,
                kunai_agent_proto::TaskKind::CollectFiles {
                    patterns: artifact_patterns.clone(),
                    upload_url: format!("/api/agent/tasks/{tid}/files"),
                    task_token: task_token.clone(),
                },
                &cancel, Some(tid),
                |stream, line| { let c = ctx.clone(); async move { c.log(&stream, &line).await; } },
            ).await;
            state.agents.revoke_transfer(&task_token).await;
            if let Err(e) = res {
                ctx.log("stderr", &format!("从探针拉取构建产物失败: {e}")).await;
            }
        }
    }
    // 收集制品（只要产物已生成）
    if need_code && !artifact_patterns.is_empty() {
        collect_artifacts(&state, &tenant_id, &build_id, &local_workdir, &artifact_patterns).await;
    }

    let final_status = match (&run_result, ctx.cancelled()) {
        (_, true) => "canceled",
        (Ok(()), false) => "succeeded",
        (Err(_), false) => "failed",
    };
    let err_detail = run_result.err().unwrap_or_default();
    sqlx::query("UPDATE build SET status = $1, finished_at = $2, steps_state = $3 WHERE id = $4")
        .bind(final_status).bind(db::now_ts()).bind(serde_json::to_string(&states_map.values().cloned().collect::<Vec<_>>()).unwrap_or_default()).bind(&build_id)
        .execute(&state.db).await.ok();
    ctx.log("stdout", &format!("构建结束: {final_status} {err_detail}")).await;
    db::audit(&state.db, &tenant_id, "system", "build.finish", "build", &build_id, if final_status == "succeeded" { "ok" } else { "failed" }, &format!("{final_status} {err_detail}")).await;
    state.cancel.lock().await.remove(&build_id);
    let run_id = get_s("run_id");
    if !run_id.is_empty() { refresh_run_status(&state, &run_id).await; }

    // 构建结束后清理本次本地工作区，避免磁盘堆积（制品已归档到 artifacts；失败重跑会自动退化为全量重跑）
    if let Some((sid, rwd)) = &ssh_ctx {
        crate::ssh::cleanup_dir(&state, &tenant_id, sid, rwd).await;
    }
    if need_code {
        if let Some(aid) = &agent_id_ctx {
            let no_cancel = Arc::new(AtomicBool::new(false));
            let _ = state.agents.dispatch_task(
                &state.db, &tenant_id, aid, &build_id, "cleanup", &build_id,
                BTreeMap::new(), vec![], 30,
                kunai_agent_proto::TaskKind::Cleanup,
                &no_cancel, None,
                |_stream, _line| async {},
            ).await;
        }
    }
    if run_id_for_cache.is_empty() {
        state.run_sources.cleanup(&source_cache_key, &state.cfg.data_dir).await;
    }
    let ws_root = state.cfg.data_dir.join("workspaces");
    if need_code && Path::new(&local_workdir).starts_with(&ws_root) {
        match tokio::fs::remove_dir_all(&local_workdir).await {
            Ok(_) => ctx.log("stdout", &format!("已清理构建工作区 {local_workdir}")).await,
            Err(e) => tracing::warn!("清理构建工作区失败 {local_workdir}: {e}"),
        }
    }

    if final_status == "failed" || final_status == "succeeded" {
        let meta = sqlx::query(
            "SELECT b.branch, b.trigger_by, b.run_id, b.job_name,
                    COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name,
                    COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name
             FROM build b
             LEFT JOIN pipeline p ON p.id = b.pipeline_id
             LEFT JOIN project pr ON pr.id = b.project_id
             WHERE b.id = $1",
        )
        .bind(&build_id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
        let (branch_s, trigger_s, run_s, job_s, pl_s, pr_s) = if let Some(m) = meta {
            (
                db::col_str(&m, "branch"),
                db::col_str(&m, "trigger_by"),
                db::col_str(&m, "run_id"),
                db::col_str(&m, "job_name"),
                db::col_str(&m, "pipeline_name"),
                db::col_str(&m, "project_name"),
            )
        } else {
            Default::default()
        };
        let event = if final_status == "failed" { "build.failed" } else { "build.succeeded" };
        let payload = json!({
            "build_id": build_id,
            "run_id": run_s,
            "project_name": pr_s,
            "pipeline_name": pl_s,
            "job_name": job_s,
            "branch": branch_s,
            "trigger_by": trigger_s,
            "error": err_detail,
        });
        fire_alerts(&state, &tenant_id, event, &payload).await;
    }
    Ok(())
}

/// 步骤类型是否需要工作区里的代码文件（approval / health_check / remote_action 不需要）
fn step_needs_code(kind: &str) -> bool {
    !matches!(kind, "approval" | "health_check" | "remote_action")
}

async fn persist_steps_state(state: &AppState, build_id: &str, sm: &BTreeMap<usize, StepState>) {
    let arr: Vec<StepState> = sm.values().cloned().collect();
    let _ = sqlx::query("UPDATE build SET steps_state = $1 WHERE id = $2").bind(serde_json::to_string(&arr).unwrap_or_default()).bind(build_id).execute(&state.db).await;
}

async fn run_with_policy(ctx: &BCtx, step: &Step, idx: usize) -> (String, i64, i64, String) {
    let t0 = Instant::now();
    if step.kind == "approval" {
        let approvers = step.approvers.clone().unwrap_or_default();
        let who_text = if approvers.is_empty() { "管理员".to_string() } else { approvers.join("、") };
        sqlx::query("UPDATE build SET status = 'waiting_approval' WHERE id = $1").bind(&ctx.build_id).execute(&ctx.state.db).await.ok();
        ctx.log("stdout", &format!("⏸ 进入人工审批节点「{}」，等待 {} 在构建详情中审批…", step.name, who_text)).await;
        let r = run_approval_gate(ctx, idx, step.timeout_secs.unwrap_or(86400).max(10), &approvers).await;
        sqlx::query("UPDATE build SET status = 'running' WHERE id = $1 AND status = 'waiting_approval'").bind(&ctx.build_id).execute(&ctx.state.db).await.ok();
        let ms = t0.elapsed().as_millis() as i64;
        return match r {
            Ok(()) => ("succeeded".into(), ms, 0, String::new()),
            Err(e) => ("failed".into(), ms, 1, e),
        };
    }
    let retries = step.retries.unwrap_or(0).clamp(0, 10);
    let timeout_secs = step.timeout_secs.unwrap_or(if matches!(step.kind.as_str(), "shell" | "deploy") { 600 } else { 300 }).max(1);
    for attempt in 0..=retries {
        let res = tokio::time::timeout(Duration::from_secs(timeout_secs as u64), run_step(ctx, step, 0)).await;
        let (code, msg) = match res {
            Ok(Ok(c)) if c == 0 => return ("succeeded".into(), t0.elapsed().as_millis() as i64, c as i64, String::new()),
            Ok(Ok(c)) => (c, format!("退出码 {c}")),
            Ok(Err(e)) => (-1, e),
            Err(_) => (-1, format!("步骤超时（超过 {} 秒）", timeout_secs)),
        };
        if attempt < retries && !ctx.cancelled() {
            ctx.log("stderr", &format!("[{}] 第 {} 次尝试失败（{}），5 秒后自动重试…", step.name, attempt + 1, msg)).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        } else {
            let ms = t0.elapsed().as_millis() as i64;
            if step.continue_on_error.unwrap_or(false) && !ctx.cancelled() {
                ctx.log("stderr", &format!("[{}] 已开启失败继续（continue-on-error），忽略失败并继续后续流程", step.name)).await;
                return ("warning".into(), ms, code as i64, format!("失败已忽略: {msg}"));
            }
            return ("failed".into(), ms, code as i64, msg);
        }
    }
    ("failed".into(), t0.elapsed().as_millis() as i64, -1, "unknown".into())
}

async fn run_approval_gate(ctx: &BCtx, step_index: usize, timeout_secs: i64, approvers: &[String]) -> Result<(), String> {
    // 不删除旧记录：服务重启后重新进入本节点时可沿用已批准的结论，不会要求重复审批
    sqlx::query("INSERT INTO approval_gate (build_id, step_index, status, created_at, required_approvers) VALUES ($1, $2, 'pending', $3, $4) ON CONFLICT (build_id, step_index) DO UPDATE SET required_approvers = EXCLUDED.required_approvers")
        .bind(&ctx.build_id).bind(step_index as i64).bind(db::now_ts()).bind(serde_json::to_string(approvers).unwrap_or_else(|_| "[]".into()))
        .execute(&ctx.state.db).await.map_err(|e| format!("创建审批记录失败: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs as u64);
    loop {
        if ctx.cancelled() { return Err("已取消".into()); }
        if Instant::now() > deadline { return Err("人工审批超时".into()); }
        let row = sqlx::query("SELECT status, approver FROM approval_gate WHERE build_id = $1 AND step_index = $2")
            .bind(&ctx.build_id).bind(step_index as i64).fetch_optional(&ctx.state.db).await;
        if let Ok(Some(r)) = row {
            let st = db::col_str(&r, "status");
            let who = db::col_str(&r, "approver");
            if st == "approved" { ctx.log("stdout", &format!("✔ 审批通过（审批人：{who}），继续执行后续节点")).await; return Ok(()); }
            if st == "rejected" { return Err(format!("审批被 {who} 拒绝")); }
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
}

pub async fn dry_run_toolchain(state: &Arc<AppState>, tenant_id: &str, tc: &Value) -> Vec<Value> {
    let installs = crate::toolchain::detect_installs_cached(state, tenant_id, false).await;
    let mut out = Vec::new();
    let Some(obj) = tc.as_object() else { return out; };
    for (k, v) in obj {
        let Some(want) = v.as_str().map(str::trim).filter(|s| !s.is_empty() && *s != "system") else { continue };
        let tool = if k == "jdk" { "java" } else { k.as_str() };
        let mut matching: Vec<_> = installs.iter().filter(|i| {
            i.version != "?" && i.tool == tool && crate::toolchain::version_matches(tool, want, &i.version)
        }).collect();
        matching.sort_by_key(|i| if i.source == "custom" { 0 } else if i.default { 1 } else { 2 });
        let first_any = installs.iter().find(|i| i.version != "?" && i.tool == tool);
        let (ok, got, raw) = match matching.first() {
            Some(inst) => (true, inst.version.clone(), inst.path.clone()),
            None => (
                false,
                first_any.map(|i| i.version.clone()).unwrap_or_else(|| "未安装".into()),
                first_any.map(|i| i.raw.clone()).unwrap_or_default(),
            ),
        };
        out.push(json!({ "tool": k, "want": want, "got": got, "raw": raw, "ok": ok, "target": "local" }));
    }
    out
}

async fn run_step(ctx: &BCtx, step: &Step, _total: usize) -> Result<i32, String> {
    let target: String = step.target.clone().unwrap_or_else(|| if ctx.target_kind.is_empty() { "local".into() } else { ctx.target_kind.clone() });
    let target = target.as_str();
    match step.kind.as_str() {
        "shell" | "deploy" => {
            let cmd = step.cmd.clone().ok_or("shell 步骤缺少 cmd")?;
            if step.kind == "deploy" && target == "remote" && step.action_id.is_some() {
                return ctx_exec_action(ctx, step.action_id.clone().unwrap()).await;
            }
            ctx.run_shell_on_target(target, &cmd, step.shell.as_deref()).await
        }
        "remote_action" => {
            let aid = step.action_id.clone().ok_or("remote_action 步骤缺少 action_id")?;
            if target == "agent" {
                let agent_id = ctx.resolved_agent_id.clone().ok_or("未解析到在线探针节点")?;
                let raw_params = step.plugin_params.clone().unwrap_or_else(|| json!({}));
                let params = ctx.substitute_json_plain(&raw_params);
                ctx.log("stdout", &format!("[执行插件] action={aid}")).await;
                if !params.is_null() && params != json!({}) {
                    ctx.log("stdout", &format!("  参数: {params}")).await;
                }
                let res = ctx.state.agents.dispatch_task(
                    &ctx.state.db, &ctx.tenant_id, &agent_id, &ctx.build_id, &ctx.step_name, &ctx.build_id,
                    ctx.env.clone(), ctx.secrets.as_ref().clone(),
                    step.timeout_secs.unwrap_or(300).max(1) as u64,
                    kunai_agent_proto::TaskKind::Plugin { action_id: aid, params },
                    &ctx.cancel, None,
                    |stream, line| { let c = ctx.clone(); async move { c.log(&stream, &line).await; } },
                ).await?;
                if let Some(err) = res.error.filter(|s| !s.is_empty()) {
                    if res.exit_code != 0 { ctx.log("stderr", &err).await; }
                }
                return Ok(res.exit_code);
            }
            ctx_exec_action(ctx, aid).await
        }
        "health_check" => {
            let services = step.services.clone().unwrap_or_default();
            let url = step.base_url.as_deref().unwrap_or("");
            ctx.log("stdout", &format!("[执行健康检查] target={target} url={} services={}", if url.is_empty() { "（无）" } else { url }, if services.is_empty() { "（无）".to_string() } else { services.join(",") })).await;
            do_health_check(ctx, target, &services, step.base_url.clone()).await
        }
        "ai_api_test" => {
            let openapi_ref = step.openapi.clone().unwrap_or_else(|| "openapi.json".into());
            let base_url = step.base_url.clone().unwrap_or_default();
            ctx.log("stdout", &format!("[执行 AI 接口测试] openapi={openapi_ref} base_url={base_url}")).await;
            let ids = generate_cases_with_ai(ctx, &openapi_ref).await?;
            run_api_cases(ctx, &ids, &base_url).await
        }
        "run_tests" | "api_test" => {
            let base_url = step.base_url.as_deref().unwrap_or("");
            ctx.log("stdout", &format!("[执行接口测试] base_url={base_url}")).await;
            let pid = sqlx::query("SELECT project_id FROM build WHERE id = $1").bind(&ctx.build_id).fetch_one(&ctx.state.db).await
                .map(|r| db::col_str(&r, "project_id")).unwrap_or_default();
            let rows = load_project_cases(&ctx.state, &ctx.tenant_id, &pid).await.map_err(|e| e.to_string())?;
            let ids: Vec<String> = rows.iter().map(|r| db::col_str(r, "id")).collect();
            run_api_cases(ctx, &ids, base_url).await
        }
        "ui_test" => {
            ctx.log("stdout", &format!("[执行 UI 测试] script={}", step.script.as_deref().unwrap_or("（默认）"))).await;
            run_playwright_test(ctx, step).await
        }
        "upload" => {
            let sid = step.server_id.clone().ok_or("upload 步骤缺少 server_id（请先在「服务器管理」添加服务器）")?;
            let pat = step.local.clone().unwrap_or_default().trim().to_string();
            let mut workdir = PathBuf::from(&ctx.workdir);
            if ctx.target_kind == "ssh" && !ctx.local_workdir.is_empty() {
                let ssh_sid = ctx.target_server.clone().ok_or("SSH 执行缺少服务器")?;
                ctx.log("stdout", &format!("同步 SSH 构建目录到本地用于上传 -> {}", ctx.local_workdir)).await;
                crate::ssh::sync_dir(&ctx.state, &ctx.tenant_id, &ssh_sid, &ctx.local_workdir, &ctx.workdir, false).await?;
                workdir = PathBuf::from(&ctx.local_workdir);
            } else if ctx.target_kind == "agent" {
                let aid = ctx.resolved_agent_id.clone().ok_or("未解析到在线探针节点")?;
                let _ = tokio::fs::create_dir_all(&ctx.local_workdir).await;
                let tid = db::new_id();
                let task_token = ctx.state.agents.grant_files_upload(&tid, PathBuf::from(&ctx.local_workdir)).await;
                ctx.log("stdout", &format!("从探针拉取待上传文件: {pat}")).await;
                let res = ctx.state.agents.dispatch_task(
                    &ctx.state.db, &ctx.tenant_id, &aid, &ctx.build_id, &ctx.step_name, &ctx.build_id,
                    BTreeMap::new(), vec![], 300,
                    kunai_agent_proto::TaskKind::CollectFiles {
                        patterns: vec![pat.clone()],
                        upload_url: format!("/api/agent/tasks/{tid}/files"),
                        task_token: task_token.clone(),
                    },
                    &ctx.cancel, Some(tid),
                    |stream, line| { let c = ctx.clone(); async move { c.log(&stream, &line).await; } },
                ).await;
                ctx.state.agents.revoke_transfer(&task_token).await;
                let res = res?;
                if res.exit_code != 0 {
                    return Err(format!("从探针拉取待上传文件失败: {}", res.error.unwrap_or_else(|| format!("exit={}", res.exit_code))));
                }
                workdir = PathBuf::from(&ctx.local_workdir);
            }
            let pattern = workdir.join(&pat).to_string_lossy().to_string();
            let mut files: Vec<String> = glob::glob(&pattern).map_err(|e| format!("上传路径 glob 无效: {e}"))?
                .filter_map(|r| r.ok()).filter(|p| p.is_file() && p.starts_with(&workdir))
                .map(|p| p.to_string_lossy().to_string()).collect();
            if files.is_empty() { return Err(format!("未找到待上传文件: {}", pat)); }
            files.sort();
            ctx.log("stdout", &format!("待上传产物 {} 个，匹配路径: {}", files.len(), pat)).await;
            for f in &files {
                let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
                ctx.log("stdout", &format!("  - {} ({:.1} KiB)", f, size as f64 / 1024.0)).await;
            }
            if let Some(raw) = step.remote_dir.as_deref() {
                let missing = undefined_platform_vars(raw, &ctx.params, &ctx.env, &ctx.branch);
                if !missing.is_empty() {
                    ctx.log("stderr", &format!("警告: 远端目录中的变量未定义，已展开为空: {}（请检查变量名拼写）", missing.join(", "))).await;
                }
            }
            let remote_dir = step.remote_dir.as_deref().map(|v| ctx.substitute_plain(v));
            let dir_display = remote_dir.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("默认目录");
            ctx.log("stdout", &format!("[执行上传] server_id={sid} local={pat} remote_dir={dir_display}")).await;
            let (code, output) = crate::upload::upload_files(&ctx.state, &ctx.tenant_id, &sid, &files, remote_dir.as_deref()).await?;
            for l in output.lines() { ctx.log("stdout", l).await; }
            ctx.log("stdout", &format!("上传结束: {}（exit={}）", if code == 0 { "成功" } else { "失败" }, code)).await;
            Ok(code as i32)
        }
        _ => Err(format!("未知步骤类型: {}", step.kind)),
    }
}

async fn ctx_exec_action(ctx: &BCtx, action_id: String) -> Result<i32, String> {
    let server = ctx.target_server.clone().ok_or("remote_action 需要 target_server")?;
    let server_id = ctx.state.mcp.resolve_server(&server).await?;
    ctx.log("stdout", &format!("run_action action_id={action_id} on {server}")).await;
    let v = ctx.state.mcp.call_tool("run_action", json!({ "serverId": server_id, "actionId": action_id }), 300).await?;
    if let Some(out) = v.get("output").and_then(|o| o.as_str()) {
        for l in out.lines() { ctx.log("stdout", l).await; }
    }
    Ok(v.get("exitCode").and_then(|c| c.as_i64()).unwrap_or(if v.get("success").and_then(|b| b.as_bool()).unwrap_or(false) { 0 } else { 1 }) as i32)
}

async fn do_health_check(ctx: &BCtx, target: &str, services: &[String], base_url: Option<String>) -> Result<i32, String> {
    let mut checks_ok = true;
    if target == "remote" {
        let server = ctx.target_server.clone().ok_or("远端健康检查需要 target_server")?;
        let server_id = ctx.state.mcp.resolve_server(&server).await?;
        let v = ctx.state.mcp.call_tool("check_server", json!({ "serverId": server_id, "services": services }), 60).await.map_err(|e| format!("check_server 失败: {e}"))?;
        let summary = serde_json::to_string(&v).unwrap_or_default();
        ctx.log("stdout", &format!("check_server: {summary}")).await;
        if let Some(arr) = v.get("services").and_then(|s| s.as_array()) {
            for s in arr {
                let state = s.get("state").and_then(|x| x.as_str()).unwrap_or("");
                if state != "active" { checks_ok = false; }
            }
        }
    }
    if let Some(url) = base_url.filter(|s| !s.is_empty()) {
        let mut ok = false;
        for attempt in 1..=3 {
            match ctx.state.http.get(&url).timeout(Duration::from_secs(8)).send().await {
                Ok(r) if r.status().is_success() => { ctx.log("stdout", &format!("HTTP {url} -> {}", r.status())).await; ok = true; break; }
                Ok(r) => ctx.log("stderr", &format!("HTTP {url} -> {} (attempt {attempt})", r.status())).await,
                Err(e) => ctx.log("stderr", &format!("HTTP {url} 连接失败: {e} (attempt {attempt})")).await,
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
        if !ok { checks_ok = false; }
    }
    Ok(if checks_ok { 0 } else { 1 })
}

fn extract_json_array(text: &str) -> Result<Value, String> {
    let cleaned = text.replace("```json", "").replace("```", "");
    let start = cleaned.find('[').ok_or("模型返回中未找到 JSON 数组")?;
    let end = cleaned.rfind(']').ok_or("模型返回中 JSON 数组未闭合")?;
    serde_json::from_str(&cleaned[start..=end]).map_err(|e| format!("JSON 解析失败: {e}"))
}

pub async fn decrypt_credential(state: &Arc<AppState>, tenant_id: &str, cred_id: &str) -> Result<String, String> {
    let row = sqlx::query("SELECT ciphertext FROM credential WHERE id = $1 AND tenant_id = $2")
        .bind(cred_id).bind(tenant_id).fetch_optional(&state.db).await.map_err(|e| e.to_string())?
        .ok_or_else(|| format!("凭据不存在: {cred_id}"))?;
    crypto::open(&state.key, &db::col_str(&row, "ciphertext"))
}

async fn generate_cases_with_ai(ctx: &BCtx, openapi_ref: &str) -> Result<Vec<String>, String> {
    let project_id: String = sqlx::query("SELECT project_id FROM build WHERE id = $1").bind(&ctx.build_id).fetch_one(&ctx.state.db).await
        .map(|r| db::col_str(&r, "project_id")).unwrap_or_default();
    let ids = generate_cases_standalone(&ctx.state, &ctx.tenant_id, &project_id, openapi_ref, &ctx.workdir, Some(&ctx.build_id)).await?;
    ctx.log("stdout", &format!("已落库 {} 条确定性用例（可审、可复跑），开始执行…", ids.len())).await;
    Ok(ids)
}

pub async fn generate_cases_standalone(
    state: &Arc<AppState>, tenant_id: &str, project_id: &str, openapi_ref: &str, workdir: &str, build_tag: Option<&str>,
) -> Result<Vec<String>, String> {
    let spec = if openapi_ref.starts_with('{') {
        openapi_ref.to_string()
    } else if openapi_ref.starts_with("http://") || openapi_ref.starts_with("https://") {
        state.http.get(openapi_ref).timeout(Duration::from_secs(15)).send().await.map_err(|e| format!("OpenAPI 拉取失败: {e}"))?
            .text().await.map_err(|e| e.to_string())?
    } else {
        let p = Path::new(workdir).join(openapi_ref);
        tokio::fs::read_to_string(&p).await.map_err(|e| format!("读取 OpenAPI 文件 {} 失败: {e}", p.display()))?
    };
    if spec.len() > 200_000 { return Err("OpenAPI 内容超过 200KB，请裁剪后再生成".into()); }

    let sys = "你是 API 测试专家。根据用户提供的 OpenAPI 规范生成确定性的 HTTP API 测试用例。只输出 JSON 数组，不要任何解释或 markdown 围栏。每个元素字段：name(string), method(GET/POST/PUT/DELETE/PATCH), path(以/开头的路径), headers(对象,可空), body(字符串,可空,合法JSON请求体), expected_status(整数)。优先覆盖正常路径、参数校验失败(400/422)、资源不存在(404)。";
    let content = crate::ai::complete_for_tenant(state, tenant_id, sys, &format!("OpenAPI 规范如下：\n\n{spec}")).await?;
    let arr = extract_json_array(&content)?;
    let items = arr.as_array().ok_or("返回非数组")?;
    let mut ids = Vec::new();
    let tenant_id = tenant_id.to_string();
    let suite = match build_tag {
        Some(b) => format!("AI · {}", &b[..b.len().min(8)]),
        None => "AI · 手动生成".to_string(),
    };
    for item in items.iter().take(100) {
        let method = item.get("method").and_then(|v| v.as_str()).unwrap_or("GET").to_uppercase();
        let path = item.get("path").and_then(|v| v.as_str()).unwrap_or("/").to_string();
        if !["GET", "POST", "PUT", "DELETE", "PATCH"].contains(&method.as_str()) || !path.starts_with('/') { continue; }
        let id = db::new_id();
        sqlx::query("INSERT INTO test_case (id, tenant_id, project_id, suite_name, name, kind, method, path, headers_json, body, expected_status, expected_contains, script, ai_generated, created_at) VALUES ($1, $2, $3, $4, $5, 'api', $6, $7, $8, $9, $10, NULL, NULL, 1, $11)")
            .bind(&id).bind(&tenant_id).bind(&project_id).bind(&suite)
            .bind(item.get("name").and_then(|v| v.as_str()).unwrap_or("AI case"))
            .bind(&method).bind(&path)
            .bind(item.get("headers").map(|h| h.to_string()).unwrap_or_else(|| "{}".into()))
            .bind(item.get("body").and_then(|b| b.as_str()).map(str::to_string))
            .bind(item.get("expected_status").and_then(|s| s.as_i64()).unwrap_or(200))
            .bind(db::now_ts()).execute(&state.db).await.map_err(|e| e.to_string())?;
        ids.push(id);
    }
    if ids.is_empty() { return Err("模型未产出有效 API 用例".into()); }
    Ok(ids)
}

async fn load_project_cases(state: &Arc<AppState>, tenant_id: &str, project_id: &str) -> sqlx::Result<Vec<sqlx::postgres::PgRow>> {
    let rows = sqlx::query("SELECT * FROM test_case WHERE tenant_id = $1 AND project_id = $2 AND kind = 'api' ORDER BY created_at DESC")
        .bind(tenant_id).bind(project_id).fetch_all(&state.db).await?;
    Ok(rows)
}

pub async fn execute_test_cases(
    state: &Arc<AppState>, tenant_id: &str, build_id: Option<&str>, case_ids: &[String], base_url: &str,
    workdir: &str, env: &BTreeMap<String, String>, params: &BTreeMap<String, String>,
) -> Result<String, String> {
    let run_id = db::new_id();
    let mut total = 0i64;
    let mut passed = 0i64;
    let b_id = build_id.map(str::to_string);
    sqlx::query("INSERT INTO test_run (id, tenant_id, build_id, kind, status, total, passed, base_url, started_at) VALUES ($1, $2, $3, 'api', 'running', 0, 0, $4, $5)")
        .bind(&run_id).bind(tenant_id).bind(&b_id).bind(base_url).bind(db::now_ts()).execute(&state.db).await.map_err(|e| e.to_string())?;

    let kind_hint = if case_ids.is_empty() { "api" } else { "" };
    let _ = kind_hint;
    for cid in case_ids {
        let row = sqlx::query("SELECT * FROM test_case WHERE id = $1 AND tenant_id = $2").bind(cid).bind(tenant_id)
            .fetch_optional(&state.db).await.map_err(|e| e.to_string())?;
        let Some(row) = row else { continue; };
        let kind = db::col_str(&row, "kind");
        let name = db::col_str(&row, "name");
        let ai = db::col_i64(&row, "ai_generated");
        total += 1;
        let t0 = Instant::now();
        let (ok, detail, evidence) = if kind == "api" {
            run_one_api_case(state, &row, base_url, params).await
        } else {
            run_playwright_case(state, &row, workdir, env).await
        };
        let ms = t0.elapsed().as_millis() as i64;
        if ok { passed += 1; }
        sqlx::query("INSERT INTO test_result (id, tenant_id, run_id, case_id, name, kind, status, duration_ms, error, evidence_path, ai_generated) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)")
            .bind(db::new_id()).bind(tenant_id).bind(&run_id).bind(cid).bind(&name).bind(&kind)
            .bind(if ok { "passed" } else { "failed" }).bind(ms).bind(if ok { None } else { Some(detail) }).bind(evidence).bind(ai)
            .execute(&state.db).await.map_err(|e| e.to_string())?;
    }
    let status = if total > 0 && passed == total { "succeeded" } else { "failed" };
    sqlx::query("UPDATE test_run SET status = $1, total = $2, passed = $3, finished_at = $4 WHERE id = $5")
        .bind(status).bind(total).bind(passed).bind(db::now_ts()).bind(&run_id).execute(&state.db).await.map_err(|e| e.to_string())?;
    Ok(run_id)
}

async fn run_api_cases(ctx: &BCtx, ids: &[String], base_url: &str) -> Result<i32, String> {
    let run_id = execute_test_cases(&ctx.state, &ctx.tenant_id, Some(&ctx.build_id), ids, base_url, &ctx.workdir, &ctx.env, &ctx.params).await?;
    let row = sqlx::query("SELECT status, total, passed FROM test_run WHERE id = $1").bind(&run_id).fetch_one(&ctx.state.db).await.map_err(|e| e.to_string())?;
    let total = db::col_i64(&row, "total");
    let passed = db::col_i64(&row, "passed");
    ctx.log("stdout", &format!("测试执行完成：{passed}/{total} 通过")).await;
    if total == 0 { ctx.log("stderr", "没有可执行的测试用例").await; return Ok(1); }
    Ok(if passed == total { 0 } else { 1 })
}

fn subst_params(s: &str, params: &BTreeMap<String, String>) -> String {
    let mut out = s.to_string();
    for (k, v) in params { out = out.replace(&format!("{{{{{k}}}}}"), v).replace(&format!("${{{k}}}"), v); }
    out
}

async fn run_one_api_case(state: &Arc<AppState>, row: &sqlx::postgres::PgRow, base_url: &str, params: &BTreeMap<String, String>) -> (bool, String, Option<String>) {
    let path = subst_params(&db::col_str(row, "path"), params);
    let url = if path.starts_with("http://") || path.starts_with("https://") {
        path
    } else if !base_url.is_empty() {
        format!("{}{}", base_url.trim_end_matches('/'), path)
    } else {
        return (false, "未指定测试目标 base_url（用例 path 为相对路径）".into(), None);
    };
    let method_str = db::col_str(row, "method");
    let method = reqwest::Method::from_bytes(method_str.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut req = state.http.request(method, &url).timeout(Duration::from_secs(15));
    let headers_str = db::col_str(row, "headers_json");
    let mut has_ct = false;
    if let Ok(map) = serde_json::from_str::<BTreeMap<String, String>>(&headers_str) {
        for (k, v) in map { if k.eq_ignore_ascii_case("content-type") { has_ct = true; } req = req.header(k, subst_params(&v, params)); }
    }
    let body = db::col_opt(row, "body").unwrap_or_default();
    if !body.is_empty() {
        if !has_ct { req = req.header("Content-Type", "application/json"); }
        req = req.body(subst_params(&body, params));
    }
    let expected = db::col_i64(row, "expected_status") as u16;
    let contains = db::col_opt(row, "expected_contains");
    match req.send().await {
        Ok(r) => {
            let st = r.status().as_u16();
            let text = r.text().await.unwrap_or_default();
            let mut ok = st == expected;
            let mut why = if st != expected { format!("期望状态 {expected}，实际 {st}") } else { String::new() };
            if let Some(c) = contains.filter(|c| !c.is_empty()) {
                if !text.contains(&c) { ok = false; why = format!("响应未包含期望内容「{c}」"); }
            }
            if !ok {
                // 保存失败证据 JSON 文件
                let evid_dir = state.cfg.data_dir.join("evidence");
                let _ = std::fs::create_dir_all(&evid_dir);
                let fname = format!("{}.json", db::new_id());
                let fp = evid_dir.join(&fname);
                let snippet: String = text.chars().take(4000).collect();
                let ev = json!({ "url": url, "method": method_str, "expected_status": expected, "actual_status": st, "body_snippet": snippet });
                if std::fs::write(&fp, serde_json::to_string_pretty(&ev).unwrap_or_default()).is_ok() {
                    return (false, format!("{why}（响应片段: {}）", snippet.chars().take(200).collect::<String>()), Some(fp.display().to_string()));
                }
                (false, why, None)
            } else { (true, String::new(), None) }
        }
        Err(e) => (false, format!("请求失败 {url}: {e}"), None),
    }
}

async fn run_playwright_test(ctx: &BCtx, step: &Step) -> Result<i32, String> {
    let script = step.script.clone().ok_or("ui_test 缺少 script（Playwright 用例路径）")?;
    let out_dir = ctx.state.cfg.data_dir.join("evidence").join(&ctx.build_id);
    std::fs::create_dir_all(&out_dir).ok();
    let cmd = format!("npx playwright test {} --reporter=line --output={}", shell_quote(&script), shell_quote(&out_dir.display().to_string()));
    let code = run_streaming_local(&ctx.state, &ctx.tenant_id, &ctx.build_id, &ctx.seq, &ctx.secrets, &ctx.step_name, &ctx.workdir, &cmd, &ctx.env, 300, &ctx.cancel).await?;
    attach_playwright_evidence(&ctx.state, &ctx.tenant_id, &ctx.build_id, &out_dir, &script).await;
    Ok(code)
}

async fn run_playwright_case(state: &Arc<AppState>, row: &sqlx::postgres::PgRow, workdir: &str, env: &BTreeMap<String, String>) -> (bool, String, Option<String>) {
    let script = db::col_str(row, "script").trim().to_string();
    if script.is_empty() { return (false, "UI 用例未配置 script 路径".into(), None); }
    let out_dir = state.cfg.data_dir.join("evidence").join(db::col_str(row, "id"));
    std::fs::create_dir_all(&out_dir).ok();
    let cmd = format!("npx playwright test {} --reporter=line --output={}", shell_quote(&script), shell_quote(&out_dir.display().to_string()));
    let cmd = with_env_prelude(&cmd, env);
    let out = Command::new(crate::shell::bash()).arg("-lc").arg(&cmd).current_dir(workdir).envs(env.clone())
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).output().await;
    match out {
        Ok(o) => {
            let ev = find_first_evidence(&out_dir);
            if o.status.success() { (true, String::new(), ev) }
            else { (false, format!("Playwright 退出码 {:?}:\n{}", o.status.code(), String::from_utf8_lossy(&o.stderr).chars().take(1500).collect::<String>()), ev) }
        }
        Err(e) => (false, format!("启动 Playwright 失败: {e}"), None),
    }
}

fn find_first_evidence(dir: &Path) -> Option<String> {
    let rd = std::fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = find_first_evidence(&p) { return Some(f); }
        } else if p.extension().map(|x| x == "png" || x == "webm").unwrap_or(false) {
            return Some(p.display().to_string());
        }
    }
    None
}

async fn attach_playwright_evidence(state: &Arc<AppState>, tenant_id: &str, build_id: &str, out_dir: &Path, script: &str) {
    let run_id = db::new_id();
    let found = find_first_evidence(out_dir);
    let ok = found.is_some() || out_dir.exists();
    sqlx::query("INSERT INTO test_run (id, tenant_id, build_id, kind, status, total, passed, base_url, started_at) VALUES ($1, $2, $3, 'ui', $4, 1, $5, NULL, $6)")
        .bind(&run_id).bind(tenant_id).bind(build_id).bind("succeeded").bind(1).bind(db::now_ts()).execute(&state.db).await.ok();
    sqlx::query("INSERT INTO test_result (id, tenant_id, run_id, case_id, name, kind, status, duration_ms, error, evidence_path, ai_generated) VALUES ($1, $2, $3, NULL, $4, 'ui', 'succeeded', 0, NULL, $5, 0)")
        .bind(db::new_id()).bind(tenant_id).bind(&run_id).bind(format!("Playwright: {script}")).bind(found.clone().or_else(|| if ok { None } else { None })).execute(&state.db).await.ok();
}

async fn collect_artifacts(state: &Arc<AppState>, tenant_id: &str, build_id: &str, workdir: &str, patterns: &[String]) {
    let dest_dir = state.cfg.data_dir.join("artifacts").join(build_id);
    std::fs::create_dir_all(&dest_dir).ok();
    let mut copied = 0;
    for pat in patterns.iter().take(20) {
        let full = format!("{}/{}", workdir.trim_end_matches('/'), pat);
        if let Ok(paths) = glob::glob(&full) {
            for p in paths.flatten().filter(|p| p.is_file()).take(20) {
                if let Ok(bytes) = std::fs::read(&p) {
                    let base = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| db::new_id());
                    let dest = dest_dir.join(format!("{}-{}", copied, base));
                    if std::fs::write(&dest, &bytes).is_ok() {
                        sqlx::query("INSERT INTO artifact (id, tenant_id, build_id, name, path, size, sha256, storage) VALUES ($1, $2, $3, $4, $5, $6, $7, 'local')")
                            .bind(db::new_id()).bind(tenant_id).bind(build_id).bind(&base).bind(dest.display().to_string())
                            .bind(bytes.len() as i64).bind(crypto::sha256_hex(&bytes)).execute(&state.db).await.ok();
                        copied += 1;
                    }
                }
            }
        }
    }
    tracing::info!("collected {copied} artifacts for build {build_id}");
}

// ───────────────────────── 部署 / 审批 / 回滚 ─────────────────────────

pub fn spawn_deployment(state: Arc<AppState>, deployment_id: String) {
    tokio::spawn(async move {
        if let Err(e) = execute_deployment(state, deployment_id).await {
            tracing::error!("deployment failed: {e}");
        }
    });
}

async fn ensure_deploy_workdir(state: &Arc<AppState>, tenant_id: &str, workdir: &str, repo_url: &str, local_dir: &str, git_cred_id: &str, branch: &str, default_branch: &str) -> Result<(), String> {
    if Path::new(workdir).is_dir() && std::fs::read_dir(workdir).map(|mut i| i.next().is_some()).unwrap_or(false) { return Ok(()); }
    tokio::fs::create_dir_all(workdir).await.map_err(|e| e.to_string())?;
    if !repo_url.is_empty() {
        let b = if branch.is_empty() { default_branch } else { branch };
        let c = format!("git clone --depth 1 --branch {} -- {}", shell_quote(b), shell_quote(repo_url)) + &format!(" {}", shell_quote(workdir));
        let mut env = crate::git_auth::plain_git_env();
        let mut guard = None;
        if let Ok(tok) = decrypt_credential(state, tenant_id, git_cred_id).await {
            if let Ok(ap) = crate::git_auth::make_askpass(&tok) { env = ap.env.clone(); guard = Some(ap); }
        }
        let out = tokio::time::timeout(Duration::from_secs(180), Command::new(crate::shell::bash()).arg("-lc").arg(&c).envs(&env).stdin(std::process::Stdio::null()).output()).await.map_err(|_| "部署前拉取代码超时".to_string())?.map_err(|e| e.to_string())?;
        drop(guard);
        if !out.status.success() { return Err(format!("部署前重新拉取代码失败: {}", String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>())); }
    } else if !local_dir.is_empty() {
        let c = format!("rsync -a --exclude target --exclude node_modules {} {}/", shell_quote(&format!("{}/", local_dir.trim_end_matches('/'))), shell_quote(workdir));
        let out = tokio::time::timeout(Duration::from_secs(120), Command::new(crate::shell::bash()).arg("-lc").arg(&c).stdin(std::process::Stdio::null()).output()).await.map_err(|_| "部署前同步本地源码超时".to_string())?.map_err(|e| e.to_string())?;
        if !out.status.success() { return Err(format!("部署前同步本地源码失败: {}", String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>())); }
    } else {
        return Err("构建工作区已清理，且项目未配置源码地址，无法重新准备".into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObservePolicy {
    pub auto_rollback: bool,
    pub observe_secs: u64,
    pub observe_interval_secs: u64,
    pub observe_fail_threshold: u64,
}

pub(crate) fn parse_observe_policy(env_cfg: &Value) -> ObservePolicy {
    let auto_rollback = env_cfg
        .get("auto_rollback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let observe_secs = env_cfg
        .get("observe_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(600);
    let observe_interval_secs = env_cfg
        .get("observe_interval_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(5)
        .clamp(2, 60);
    let observe_fail_threshold = env_cfg
        .get("observe_fail_threshold")
        .and_then(|v| v.as_u64())
        .unwrap_or(2)
        .clamp(1, 10);
    ObservePolicy {
        auto_rollback,
        observe_secs,
        observe_interval_secs,
        observe_fail_threshold,
    }
}

async fn probe_deploy_health_once(
    ctx: &BCtx,
    health_steps: &[&Step],
    total_steps: usize,
    base_url: &str,
    deploy_services: &[String],
) -> (bool, i64, String) {
    let started = Instant::now();
    if !health_steps.is_empty() {
        let mut all_ok = true;
        let mut failed_name = String::new();
        for hs in health_steps {
            let code = run_step(ctx, hs, total_steps).await.unwrap_or(1);
            if code != 0 {
                all_ok = false;
                if failed_name.is_empty() {
                    failed_name = hs.name.clone();
                }
            }
        }
        let detail = if all_ok {
            format!("{} 个健康检查步骤通过", health_steps.len())
        } else {
            format!("步骤「{failed_name}」未通过")
        };
        (all_ok, started.elapsed().as_millis() as i64, detail)
    } else if !base_url.is_empty() {
        match ctx.state.http.get(base_url).timeout(Duration::from_secs(8)).send().await {
            Ok(r) => {
                let code = r.status().as_u16();
                let ok = r.status().is_success();
                (ok, started.elapsed().as_millis() as i64, format!("HTTP {code}"))
            }
            Err(e) => (
                false,
                started.elapsed().as_millis() as i64,
                format!("连接失败: {}", e.to_string().chars().take(120).collect::<String>()),
            ),
        }
    } else if !deploy_services.is_empty() && ctx.target_kind == "remote" {
        let code = do_health_check(ctx, "remote", deploy_services, None).await.unwrap_or(1);
        let ok = code == 0;
        (
            ok,
            started.elapsed().as_millis() as i64,
            if ok { "远端服务均 active".into() } else { "存在非 active 服务".into() },
        )
    } else {
        (true, 0, "无健康检查目标".into())
    }
}

pub async fn execute_deployment(state: Arc<AppState>, dep_id: String) -> Result<(), String> {
    let pre = sqlx::query("SELECT tenant_id, environment_id FROM deployment WHERE id = $1")
        .bind(&dep_id).fetch_one(&state.db).await.map_err(|e| format!("deployment not found: {e}"))?;
    let lock_tid = db::col_str(&pre, "tenant_id");
    let lock_eid = db::col_str(&pre, "environment_id");
    let env_lock = state.get_env_lock(&format!("{lock_tid}:{lock_eid}")).await;
    let _env_guard = env_lock.lock_owned().await;

    let row = sqlx::query("SELECT d.*, e.name AS env_name, e.env_type, e.config_json, p.steps_json, p.target_kind, p.target_server, b.workdir, b.pipeline_id, b.branch, pr.name AS project_name, pr.repo_url, pr.local_dir, pr.git_cred_id, pr.default_branch FROM deployment d JOIN environment e ON e.id = d.environment_id JOIN build b ON b.id = d.build_id JOIN pipeline p ON p.id = b.pipeline_id JOIN project pr ON pr.id = b.project_id WHERE d.id = $1")
        .bind(&dep_id).fetch_one(&state.db).await.map_err(|e| format!("deployment not found: {e}"))?;
    let get_s = |c: &str| db::col_str(&row, c);
    let tenant_id = get_s("tenant_id");
    let environment_id_s = get_s("environment_id");
    let env_name_s = get_s("env_name");
    let env_type_s = get_s("env_type");
    let project_name_s = get_s("project_name");
    let build_id_s = get_s("build_id");
    let strategy_s = get_s("strategy");
    let deployed_by_s = get_s("deployed_by");
    let rollback_of_s = get_s("rollback_of");
    let env_cfg: Value = serde_json::from_str(&get_s("config_json")).unwrap_or(json!({}));
    let policy = parse_observe_policy(&env_cfg);
    let target_kind = env_cfg.get("target_kind").and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| get_s("target_kind"));
    let target_server = env_cfg.get("target_server").and_then(|v| v.as_str()).map(str::to_string)
        .or_else(|| { let s = get_s("target_server"); if s.is_empty() { None } else { Some(s) } });
    let steps: Vec<Step> = serde_json::from_str(&get_s("steps_json")).unwrap_or_default();
    let workdir = get_s("workdir");
    let repo_url = get_s("repo_url");
    let local_dir = get_s("local_dir");
    let git_cred_id = get_s("git_cred_id");
    let branch = get_s("branch");
    let default_branch = get_s("default_branch");
    let base_url = env_cfg.get("base_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let deploy_services: Vec<String> = env_cfg.get("services").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();

    sqlx::query("UPDATE deployment SET status = $1, error = NULL WHERE id = $2").bind("running").bind(&dep_id).execute(&state.db).await.ok();

    let ctx = BCtx {
        state: state.clone(), tenant_id: tenant_id.clone(), build_id: format!("deploy-{dep_id}"), seq: Arc::new(AtomicI64::new(0)), secrets: Arc::new(vec![]),
        secret_keys: Arc::new(Default::default()),
        workdir: workdir.clone(), local_workdir: workdir.clone(), env: BTreeMap::new(), params: BTreeMap::new(),
        branch: if branch.is_empty() { default_branch.clone() } else { branch.clone() },
        cancel: Arc::new(AtomicBool::new(false)), target_kind, target_server, step_name: String::new(),
        resolved_agent_id: None, agent_os: None, agent_security_mode: None,
    };

    let run: Result<Value, (String, Value)> = async {
        if ctx.target_kind != "remote" {
            ensure_deploy_workdir(&state, &tenant_id, &workdir, &repo_url, &local_dir, &git_cred_id, &branch, &default_branch)
                .await
                .map_err(|e| (e, json!({})))?;
        }
        let mut deploy_steps: Vec<&Step> = steps.iter().filter(|s| s.kind == "remote_action" || s.kind == "deploy").collect();
        if deploy_steps.is_empty() {
            deploy_steps = steps.iter().filter(|s| s.kind == "shell" && s.name.to_lowercase().contains("deploy")).collect();
        }
        if deploy_steps.is_empty() {
            return Err(("流水线中未定义部署步骤（kind=remote_action 或 deploy）".into(), json!({})));
        }

        for s in &deploy_steps {
            let code = run_step(&ctx, s, steps.len())
                .await
                .map_err(|e| (format!("部署步骤 {} 出错: {e}", s.name), json!({})))?;
            if code != 0 {
                return Err((format!("部署步骤 {} 失败 exit={code}", s.name), json!({})));
            }
        }

        let health_steps: Vec<&Step> = steps.iter().filter(|s| s.kind == "health_check").collect();
        let has_health_target = !health_steps.is_empty()
            || !base_url.is_empty()
            || (!deploy_services.is_empty() && ctx.target_kind == "remote");

        if has_health_target && policy.observe_secs > 0 {
            sqlx::query("UPDATE deployment SET status = 'observing' WHERE id = $1")
                .bind(&dep_id).execute(&state.db).await.ok();
            let mut samples: Vec<Value> = Vec::new();
            let mut fail_count = 0u64;
            let mut seq = 0u64;
            let deadline = Instant::now() + Duration::from_secs(policy.observe_secs);
            loop {
                seq += 1;
                let (sample_ok, latency_ms, detail) = probe_deploy_health_once(
                    &ctx, &health_steps, steps.len(), &base_url, &deploy_services,
                ).await;
                if !sample_ok {
                    fail_count += 1;
                }
                samples.push(json!({
                    "seq": seq,
                    "at": db::now_ts(),
                    "ok": sample_ok,
                    "latency_ms": latency_ms,
                    "detail": detail,
                }));
                let health_obj = json!({
                    "health_url": if base_url.is_empty() { Value::Null } else { Value::String(base_url.clone()) },
                    "services": deploy_services,
                    "observe_secs": policy.observe_secs,
                    "observe_interval_secs": policy.observe_interval_secs,
                    "observe_fail_threshold": policy.observe_fail_threshold,
                    "fail_count": fail_count,
                    "ok": fail_count < policy.observe_fail_threshold,
                    "samples": samples,
                });
                let live_hj = serde_json::to_string(&health_obj).unwrap_or_else(|_| "{}".into());
                sqlx::query("UPDATE deployment SET health_json = $1 WHERE id = $2")
                    .bind(&live_hj).bind(&dep_id).execute(&state.db).await.ok();

                if fail_count >= policy.observe_fail_threshold {
                    return Err((
                        format!("部署观察期健康检查失败（累计失败 {fail_count} 次，达到阈值 {}）", policy.observe_fail_threshold),
                        health_obj,
                    ));
                }
                let now = Instant::now();
                if now >= deadline {
                    return Ok(health_obj);
                }
                let sleep_for = Duration::from_secs(policy.observe_interval_secs).min(deadline - now);
                tokio::time::sleep(sleep_for).await;
            }
        }

        let mut health_obj = json!({});
        let mut healthy = true;
        if !health_steps.is_empty() {
            let n_h = health_steps.len();
            for hs in &health_steps {
                let code = run_step(&ctx, hs, steps.len()).await.unwrap_or(1);
                if code != 0 { healthy = false; }
            }
            health_obj = json!({ "steps_checked": n_h, "ok": healthy });
        } else if !base_url.is_empty() {
            let code = do_health_check(&ctx, "local", &[], Some(base_url.clone())).await.unwrap_or(1);
            health_obj = json!({ "health_url": base_url, "ok": code == 0 });
            if code != 0 { healthy = false; }
        } else if !deploy_services.is_empty() && ctx.target_kind == "remote" {
            let code = do_health_check(&ctx, "remote", &deploy_services, None).await.unwrap_or(1);
            health_obj = json!({ "services": deploy_services, "ok": code == 0 });
            if code != 0 { healthy = false; }
        }

        if healthy { Ok(health_obj) } else { Err(("部署后健康检查未通过".into(), health_obj)) }
    }.await;

    let ok = run.is_ok();
    let (err, mut health_val) = match run {
        Ok(h) => (None, h),
        Err((e, h)) => (Some(e), h),
    };
    let health_json = serde_json::to_string(&health_val).unwrap_or_else(|_| "{}".into());
    sqlx::query("UPDATE deployment SET status = $1, error = $2, health_json = $3, finished_at = $4 WHERE id = $5")
        .bind(if ok { "succeeded" } else { "failed" }).bind(&err).bind(&health_json).bind(db::now_ts()).bind(&dep_id)
        .execute(&state.db).await.ok();
    db::audit(&state.db, &tenant_id, "system", "deployment.finish", "deployment", &dep_id, if ok { "ok" } else { "failed" }, &err.clone().unwrap_or_else(|| "ok".into())).await;

    // 关键：在触发通知或自动回滚前释放环境互斥锁，避免回滚任务获取 env_lock 死锁
    drop(_env_guard);

    let dep_payload = json!({
        "deployment_id": dep_id,
        "build_id": build_id_s,
        "project_name": project_name_s,
        "env_name": env_name_s,
        "env_type": env_type_s,
        "strategy": strategy_s,
        "deployed_by": deployed_by_s,
        "branch": branch,
        "error": err,
    });
    if ok {
        fire_alerts(&state, &tenant_id, "deployment.succeeded", &dep_payload).await;
    } else {
        fire_alerts(&state, &tenant_id, "deployment.failed", &dep_payload).await;
        if policy.auto_rollback
            && rollback_of_s.is_empty()
            && strategy_s != "rollback"
            && strategy_s != "auto_rollback"
        {
            let prev = sqlx::query(
                "SELECT build_id FROM deployment WHERE environment_id = $1 AND tenant_id = $2 \
                 AND status = 'succeeded' AND build_id != $3 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(&environment_id_s)
            .bind(&tenant_id)
            .bind(&build_id_s)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
            if let Some(prev_row) = prev {
                let prev_build = db::col_str(&prev_row, "build_id");
                if let Ok(rb_dep_id) = create_and_dispatch_deployment(
                    &state,
                    &tenant_id,
                    &prev_build,
                    &environment_id_s,
                    "auto_rollback",
                    "system:auto_rollback",
                    "admin",
                    Some(&dep_id),
                    false,
                ).await {
                    if let Some(obj) = health_val.as_object_mut() {
                        obj.insert("auto_rollback_deployment_id".into(), Value::String(rb_dep_id.clone()));
                        obj.insert("auto_rollback_to_build".into(), Value::String(prev_build.clone()));
                    }
                    let updated_hj = serde_json::to_string(&health_val).unwrap_or_else(|_| "{}".into());
                    sqlx::query("UPDATE deployment SET health_json = $1 WHERE id = $2")
                        .bind(&updated_hj).bind(&dep_id).execute(&state.db).await.ok();
                    db::audit(
                        &state.db,
                        &tenant_id,
                        "system:auto_rollback",
                        "deployment.auto_rollback",
                        "deployment",
                        &rb_dep_id,
                        "ok",
                        &format!("failed={dep_id} -> build={prev_build}"),
                    ).await;
                    let rb_payload = json!({
                        "deployment_id": dep_id,
                        "build_id": build_id_s,
                        "rollback_deployment_id": rb_dep_id,
                        "rollback_to_build": prev_build,
                        "project_name": project_name_s,
                        "env_name": env_name_s,
                        "env_type": env_type_s,
                        "strategy": "auto_rollback",
                        "deployed_by": "system:auto_rollback",
                        "branch": branch,
                        "error": err,
                    });
                    fire_alerts(&state, &tenant_id, "deployment.auto_rollback", &rb_payload).await;
                }
            }
        }
    }
    Ok(())
}

pub async fn create_and_dispatch_deployment(
    state: &Arc<AppState>, tenant_id: &str, build_id: &str, environment_id: &str,
    strategy: &str, deployed_by: &str, role: &str, rollback_of: Option<&str>, force_approval: bool,
) -> Result<String, String> {
    let env_row = sqlx::query("SELECT * FROM environment WHERE id = $1 AND tenant_id = $2").bind(environment_id).bind(tenant_id)
        .fetch_optional(&state.db).await.map_err(|e| e.to_string())?.ok_or("环境不存在")?;
    let env_type = db::col_str(&env_row, "env_type");
    let env_cfg: Value = serde_json::from_str(&db::col_str(&env_row, "config_json")).unwrap_or(json!({}));
    let project_id = db::col_str(&env_row, "project_id");
    let cfg_approval = env_cfg.get("require_approval").and_then(|v| v.as_bool()).unwrap_or(false);
    let need_approval = strategy != "auto_rollback"
        && (force_approval || cfg_approval || (env_type != "test" && role != "admin"));

    let dep_id = db::new_id();
    let status = if need_approval { "awaiting_approval" } else { "queued" };
    sqlx::query("INSERT INTO deployment (id, tenant_id, project_id, build_id, environment_id, status, strategy, rollback_of, deployed_by, health_json, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, '{}', $10)")
        .bind(&dep_id).bind(tenant_id).bind(&project_id).bind(build_id).bind(environment_id).bind(status)
        .bind(strategy).bind(rollback_of).bind(deployed_by).bind(db::now_ts()).execute(&state.db).await.map_err(|e| e.to_string())?;
    if need_approval {
        db::audit(&state.db, tenant_id, deployed_by, "deployment.await_approval", "deployment", &dep_id, "ok", &format!("env_type={env_type}")).await;
    } else {
        spawn_deployment(state.clone(), dep_id.clone());
    }
    Ok(dep_id)
}

pub async fn dispatch_alert_test(state: &Arc<AppState>, tenant_id: &str, rule_id: &str) -> Result<String, String> {
    let row = sqlx::query("SELECT * FROM alert_rule WHERE id = $1 AND tenant_id = $2").bind(rule_id).bind(tenant_id)
        .fetch_optional(&state.db).await.map_err(|e| e.to_string())?.ok_or("告警规则不存在")?;
    deliver_alert(state, tenant_id, &row, "alert.test", &json!({
        "project_name": "KunAIFlow",
        "pipeline_name": "通知通道连通性测试",
        "branch": "main",
        "trigger_by": "admin",
        "message": "这是一条来自 KunAIFlow 的测试通知卡片"
    })).await
}

async fn deliver_alert(state: &Arc<AppState>, tenant_id: &str, rule: &sqlx::postgres::PgRow, event: &str, payload: &Value) -> Result<String, String> {
    let channel = db::col_str(rule, "channel");
    let target = db::col_str(rule, "target");
    let rule_id = db::col_str(rule, "id");
    let secret_ct = db::col_str(rule, "secret_ciphertext");
    let secret = if !secret_ct.is_empty() {
        crypto::open(&state.key, &secret_ct).unwrap_or_default()
    } else {
        String::new()
    };
    let (status, detail) = if channel == "email" {
        match crate::notify::load_smtp_config(state, tenant_id).await {
            Some(smtp_cfg) => crate::notify::send_email_notification(&smtp_cfg, &target, event, payload, true).await,
            None => ("failed".to_string(), "尚未配置邮件 SMTP 服务器，请先在「审计与告警」配置 SMTP".to_string()),
        }
    } else {
        crate::notify::send_notification(
            &state.http, &channel, &target, &secret, tenant_id, event, payload,
        ).await
    };
    sqlx::query("INSERT INTO alert_delivery (id, tenant_id, rule_id, event, channel, status, detail, ts) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(db::new_id()).bind(tenant_id).bind(&rule_id).bind(event).bind(&channel).bind(&status).bind(&detail).bind(db::now_ts())
        .execute(&state.db).await.ok();
    if status == "sent" { Ok(detail) } else { Err(detail) }
}

pub async fn fire_alerts(state: &Arc<AppState>, tenant_id: &str, event: &str, payload: &Value) {
    let Ok(rules) = sqlx::query("SELECT * FROM alert_rule WHERE tenant_id = $1 AND enabled = 1").bind(tenant_id).fetch_all(&state.db).await else { return; };
    for r in rules {
        let re = db::col_str(&r, "event");
        let matched = re == "*" || re == event || (re.ends_with('*') && event.starts_with(re.trim_end_matches('*')));
        if matched { let _ = deliver_alert(state, tenant_id, &r, event, payload).await; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undefined_platform_vars_reports_typos() {
        let params = BTreeMap::new();
        let env = BTreeMap::new();
        assert_eq!(undefined_platform_vars("/a/${inputs.BRANC}/${inputs.BRANCH}/${HOME}", &params, &env, "main"), vec!["${inputs.BRANC}".to_string()]);
    }

    #[test]
    fn expand_expressions_inputs_env_secrets_and_branch() {
        let mut params = BTreeMap::new();
        params.insert("ENV".into(), "prod".to_string());
        params.insert("TAG".into(), "v1".to_string());
        let mut env = BTreeMap::new();
        env.insert("FOO".into(), "bar".to_string());
        env.insert("TOKEN".into(), "s3cr3t".to_string());
        let out = expand_expressions(
            "echo ${{ inputs.ENV }} ${{inputs.TAG}} ${{ env.FOO }} ${{ secrets.TOKEN }} ${{ inputs.BRANCH }} ${{ unknown.X }}",
            &params, &env, "main",
        );
        assert_eq!(out, "echo prod v1 bar s3cr3t main ");
        assert!(!out.contains("${{"));
        let out = expand_expressions(
            "echo ${inputs.ENV} ${env.FOO} ${secrets.TOKEN} ${inputs.BRANCH} ${branch} ${branch#origin/} ${productType} ${unknown.X}",
            &params, &env, "origin/main",
        );
        assert_eq!(out, "echo prod bar s3cr3t origin/main origin/main main ${productType} ${unknown.X}");
        let out = expand_expressions("echo ${inputs.BRANCH#origin/}", &params, &env, "v3.20.36");
        assert_eq!(out, "echo v3.20.36");
        let out = expand_expressions(
            "echo ${inputs.BRANCH#origin/} ${inputs.BRANCH##*/} ${inputs.BRANCH%/*} ${inputs.BRANCH/ori/ORI} ${inputs.BRANCH:0:3}",
            &params, &env, "origin/v3.20.36",
        );
        assert_eq!(out, "echo v3.20.36 v3.20.36 origin ORIgin/v3.20.36 ori");
    }

    #[test]
    fn remote_env_prelude_exports_pipeline_env() {
        let mut env = BTreeMap::new();
        env.insert("KF_TOOLCHAIN_BIN".into(), "/opt/jdk/bin".to_string());
        env.insert("JAVA_HOME".into(), "/opt/jdk".to_string());
        env.insert("ENV".into(), "prod".to_string());
        env.insert("BAD KEY".into(), "x".to_string());
        let pre = remote_env_prelude(&env);
        assert!(pre.contains("export PATH='/opt/jdk/bin':\"$PATH\";"));
        assert!(pre.contains("export JAVA_HOME='/opt/jdk';"));
        assert!(pre.contains("export ENV='prod';"));
        assert!(!pre.contains("BAD KEY"));
        assert!(!pre.contains("KF_TOOLCHAIN_BIN="));
    }

    #[test]
    fn exec_context_formats_params_env_and_masks_short_secrets() {
        let mut params = BTreeMap::new();
        params.insert("ENV".into(), "staging".to_string());
        params.insert("SHORT_TOK".into(), "ab".to_string());
        let mut env = BTreeMap::new();
        env.insert("APP_MODE".into(), "release".to_string());
        env.insert("JAVA_HOME".into(), "/Library/Java/azul-21".to_string());
        env.insert("SHORT_TOK".into(), "ab".to_string());
        let mut secret_keys = std::collections::HashSet::new();
        secret_keys.insert("SHORT_TOK".to_string());

        let lines = format_exec_context("main", &params, &env, &secret_keys);
        assert_eq!(lines[0], "[上下文] 触发参数: BRANCH=main, ENV=staging, SHORT_TOK=***");
        assert_eq!(lines[1], "[上下文] 环境变量:");
        assert!(lines.contains(&"  APP_MODE=release".to_string()));
        assert!(lines.contains(&"  JAVA_HOME=/Library/Java/azul-21".to_string()));
        assert!(lines.contains(&"  SHORT_TOK=***".to_string()));
        assert!(!lines.iter().any(|l| l.contains("=ab")));
    }

    #[test]
    fn command_preview_formats_single_and_multiline_commands() {
        assert_eq!(
            format_command_preview("agent", None, "mvn clean package"),
            vec!["[执行命令] (agent)", "$ mvn clean package"]
        );
        assert_eq!(
            format_command_preview("agent", Some("auto"), "echo hi"),
            vec!["[执行命令] (agent)", "$ echo hi"]
        );
        assert_eq!(
            format_command_preview("agent", Some("powershell"), "echo 1\necho 2"),
            vec!["[执行命令] (agent · powershell)", "$ echo 1", "  echo 2"]
        );
    }

    #[test]
    fn format_bytes_scales_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(12 * 1024 + 410), "12.4 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.00 MB");
    }

    #[test]
    fn observe_policy_defaults_and_clamps() {
        assert_eq!(
            parse_observe_policy(&json!({})),
            ObservePolicy {
                auto_rollback: false,
                observe_secs: 0,
                observe_interval_secs: 5,
                observe_fail_threshold: 2,
            }
        );
        assert_eq!(
            parse_observe_policy(&json!({
                "auto_rollback": true,
                "observe_secs": 9999,
                "observe_interval_secs": 1,
                "observe_fail_threshold": 0,
            })),
            ObservePolicy {
                auto_rollback: true,
                observe_secs: 600,
                observe_interval_secs: 2,
                observe_fail_threshold: 1,
            }
        );
    }
}
