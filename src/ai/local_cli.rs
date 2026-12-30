use super::*;

// ─────────────── Server-Side Local CLI Discovery & Execution (Admin-Only) ───────────────

#[derive(Clone, Debug, Serialize)]
pub struct LocalCliModel {
    pub id: String,
    pub label: String,
    pub effort_levels: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LocalCliOption {
    pub label: &'static str,
    pub command: &'static str,
    pub installed: bool,
    pub path: Option<String>,
    pub default_model: Option<String>,
    pub default_effort: Option<String>,
    pub models: Vec<LocalCliModel>,
    pub effort_levels: Vec<String>,
    pub supports_effort: bool,
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(super) fn canonical_local_cli(raw: &str) -> Option<(&'static str, &'static str)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let first = trimmed.split_whitespace().next().unwrap_or(trimmed);
    let base = Path::new(first)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(first)
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .to_ascii_lowercase();
    ALLOWED_LOCAL_CLIS
        .iter()
        .copied()
        .find(|(_, cmd)| cmd.eq_ignore_ascii_case(&base))
}

fn augmented_cli_path() -> OsString {
    let mut parts: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut push = |p: PathBuf| {
        if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
            parts.push(p);
        }
    };
    if let Some(existing) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&existing) {
            push(p);
        }
    }
    if let Some(home) = home_dir() {
        push(home.join(".local/bin"));
        push(home.join(".cargo/bin"));
        push(home.join(".npm-global/bin"));
    }
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        push(PathBuf::from(extra));
    }
    std::env::join_paths(parts).unwrap_or_default()
}

fn find_executable(cmd: &str, path: &OsStr) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        let candidate = dir.join(cmd);
        if candidate.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = candidate.metadata() {
                    if meta.permissions().mode() & 0o111 != 0 {
                        return Some(candidate);
                    }
                }
            }
            #[cfg(not(unix))]
            {
                return Some(candidate);
            }
        }
    }
    None
}

fn canonical_effort_list(efforts: &HashSet<&'static str>) -> Vec<String> {
    EFFORT_ORDER
        .iter()
        .copied()
        .filter(|level| efforts.contains(level))
        .map(str::to_owned)
        .collect()
}

fn push_unique_cli_model(
    models: &mut Vec<LocalCliModel>,
    id: impl AsRef<str>,
    label: impl AsRef<str>,
    effort_levels: Option<Vec<String>>,
) {
    let id = id.as_ref().trim();
    if id.is_empty() || models.iter().any(|m| m.id == id) {
        return;
    }
    let label = label.as_ref().trim();
    models.push(LocalCliModel {
        id: id.to_owned(),
        label: if label.is_empty() { id } else { label }.to_owned(),
        effort_levels,
    });
}

fn parse_toml_top_level_string(contents: &str, target_key: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            break;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != target_key {
            continue;
        }
        let val = val.trim();
        let unquoted = if let Some(rest) = val.strip_prefix('"') {
            rest.split('"').next().unwrap_or_default()
        } else if let Some(rest) = val.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or_default()
        } else {
            val.split('#').next().unwrap_or_default().trim()
        };
        let cleaned = unquoted.trim();
        if !cleaned.is_empty() {
            return Some(cleaned.to_owned());
        }
    }
    None
}

fn read_json_object(path: &Path) -> Option<Map<String, Value>> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&raw).ok()?.as_object().cloned()
}

fn split_agy_model_effort(id: &str) -> (&str, Option<&'static str>) {
    let lower = id.to_ascii_lowercase();
    for (suffix, canonical) in [
        ("-xhigh", "xhigh"),
        ("-medium", "medium"),
        ("-high", "high"),
        ("-low", "low"),
        ("-max", "max"),
    ] {
        if lower.ends_with(suffix) && id.len() > suffix.len() {
            return (&id[..id.len() - suffix.len()], Some(canonical));
        }
    }
    (id, None)
}

fn strip_ansi_csi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            while let Some(&next) = chars.peek() {
                chars.next();
                if ('\x40'..='\x7e').contains(&next) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn strip_label_effort_suffix(label: &str, effort: &str) -> String {
    let trimmed = label.trim();
    if let Some(open) = trimmed.rfind('(') {
        if trimmed.ends_with(')') {
            let inner = trimmed[open + 1..trimmed.len() - 1].trim();
            if normalize_reasoning_effort(inner) == Some(effort) {
                return trimmed[..open].trim().to_owned();
            }
        }
    }
    trimmed.to_owned()
}

pub fn parse_agy_models(output: &str) -> Vec<LocalCliModel> {
    let mut models: Vec<LocalCliModel> = Vec::new();
    for raw_line in output.lines() {
        let segment = raw_line.rsplit('\r').next().unwrap_or(raw_line);
        let cleaned = strip_ansi_csi(segment);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() || trimmed.starts_with("Fetching") || trimmed.starts_with("Error:") {
            continue;
        }
        let Some((raw_id, raw_label)) = trimmed.split_once('\t').or_else(|| trimmed.split_once("  ")) else {
            continue;
        };
        let id = raw_id.trim();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
        {
            continue;
        }
        let (base_id, maybe_effort) = split_agy_model_effort(id);
        let clean_label = match maybe_effort {
            Some(eff) => strip_label_effort_suffix(raw_label, eff),
            None => raw_label.trim().to_owned(),
        };
        let clean_label = if clean_label.is_empty() {
            base_id.to_owned()
        } else {
            clean_label
        };
        if let Some(existing) = models.iter_mut().find(|m| m.id == base_id) {
            if let Some(eff) = maybe_effort {
                let levels = existing.effort_levels.get_or_insert_with(Vec::new);
                if !levels.iter().any(|l| l == eff) {
                    levels.push(eff.to_owned());
                }
            }
        } else {
            let levels = maybe_effort.into_iter().map(str::to_owned).collect::<Vec<_>>();
            models.push(LocalCliModel {
                id: base_id.to_owned(),
                label: clean_label,
                effort_levels: Some(levels),
            });
        }
    }
    for m in &mut models {
        if let Some(levels) = &mut m.effort_levels {
            levels.sort_by_key(|l| EFFORT_ORDER.iter().position(|&k| k == l).unwrap_or(usize::MAX));
            levels.dedup();
        }
    }
    models
}

pub fn parse_ollama_list(output: &str) -> Vec<LocalCliModel> {
    let mut models = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let name = trimmed.split_whitespace().next().unwrap_or_default();
        if name.is_empty() || name.eq_ignore_ascii_case("NAME") {
            continue;
        }
        push_unique_cli_model(&mut models, name, name, None);
    }
    models
}

fn discover_codex_dir(dir: &Path) -> (Option<String>, Option<String>, Vec<LocalCliModel>, Vec<String>) {
    let config_toml = std::fs::read_to_string(dir.join("config.toml")).unwrap_or_default();
    let default_model = parse_toml_top_level_string(&config_toml, "model");
    let default_effort = parse_toml_top_level_string(&config_toml, "model_reasoning_effort")
        .and_then(|r| normalize_reasoning_effort(&r).map(str::to_owned));
    let catalog = std::fs::read_to_string(dir.join("models_cache.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    let mut entries: Vec<(i64, usize, LocalCliModel)> = Vec::new();
    let mut all_efforts: HashSet<&'static str> = HashSet::new();
    if let Some(items) = catalog.as_ref().and_then(|v| v.get("models")).and_then(Value::as_array) {
        for (idx, item) in items.iter().enumerate() {
            let Some(slug) = item.get("slug").or_else(|| item.get("id")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let vis = item.get("visibility").and_then(Value::as_str).map(str::trim);
            if vis.is_some_and(|v| v != "list") && default_model.as_deref() != Some(slug) {
                continue;
            }
            let label = item.get("display_name").or_else(|| item.get("displayName")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(slug);
            let priority = item.get("priority").and_then(Value::as_i64).unwrap_or(i64::MAX);
            let model_efforts = item.get("supported_reasoning_levels").and_then(Value::as_array).map(|arr| {
                let mut per = HashSet::new();
                for l in arr {
                    if let Some(e) = l.get("effort").and_then(Value::as_str).and_then(normalize_reasoning_effort) {
                        all_efforts.insert(e);
                        per.insert(e);
                    }
                }
                canonical_effort_list(&per)
            });
            entries.push((priority, idx, LocalCliModel { id: slug.into(), label: label.into(), effort_levels: model_efforts }));
        }
    }
    entries.sort_by_key(|(p, i, _)| (*p, *i));
    let mut models = Vec::new();
    for (_, _, m) in entries {
        push_unique_cli_model(&mut models, m.id, m.label, m.effort_levels);
    }
    if let Some(def) = &default_model {
        if !models.iter().any(|m| m.id == *def) {
            models.insert(0, LocalCliModel { id: def.clone(), label: def.clone(), effort_levels: None });
        }
    }
    let mut efforts = canonical_effort_list(&all_efforts);
    if efforts.is_empty() {
        efforts = ["low", "medium", "high"].into_iter().map(str::to_owned).collect();
    }
    (default_model, default_effort, models, efforts)
}

fn discover_claude_dir(dir: &Path) -> (Option<String>, Option<String>, Vec<LocalCliModel>, Vec<String>) {
    let mut merged = read_json_object(&dir.join("settings.json")).unwrap_or_default();
    if let Some(local) = read_json_object(&dir.join("settings.local.json")) {
        for k in ["model", "effortLevel"] {
            if let Some(v) = local.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                merged.insert(k.into(), Value::String(v.to_owned()));
            }
        }
        if let Some(arr) = local.get("availableModels").filter(|v| v.is_array()) {
            merged.insert("availableModels".into(), arr.clone());
        }
        if let Some(lenv) = local.get("env").and_then(Value::as_object) {
            let entry = merged.entry("env").or_insert_with(|| Value::Object(Map::new()));
            if let Some(base) = entry.as_object_mut() {
                for (k, v) in lenv {
                    base.insert(k.clone(), v.clone());
                }
            }
        }
    }
    let env = merged.get("env").and_then(Value::as_object);
    let env_str = |k: &str| env.and_then(|m| m.get(k)).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let default_model = merged.get("model").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
        .or_else(|| env_str("ANTHROPIC_MODEL"));
    let default_effort = merged.get("effortLevel").and_then(Value::as_str).and_then(normalize_reasoning_effort)
        .or_else(|| env_str("CLAUDE_CODE_EFFORT_LEVEL").as_deref().and_then(normalize_reasoning_effort))
        .map(str::to_owned);
    let mut models = Vec::new();
    if let Some(items) = merged.get("availableModels").and_then(Value::as_array) {
        for item in items {
            if let Some(id) = item.as_str() {
                push_unique_cli_model(&mut models, id, id, None);
            } else if let Some(id) = item.get("id").or_else(|| item.get("name")).and_then(Value::as_str) {
                let lbl = item.get("displayName").or_else(|| item.get("display_name")).or_else(|| item.get("label")).and_then(Value::as_str).unwrap_or(id);
                push_unique_cli_model(&mut models, id, lbl, None);
            }
        }
    }
    let has_custom = !models.is_empty() || env_str("ANTHROPIC_MODEL").is_some();
    if let Some(def) = &default_model {
        push_unique_cli_model(&mut models, def, def, None);
    }
    for k in ["ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_SMALL_FAST_MODEL"] {
        if let Some(m) = env_str(k) {
            push_unique_cli_model(&mut models, &m, &m, None);
        }
    }
    if !has_custom {
        for (id, lbl) in [("sonnet", "Claude Sonnet"), ("opus", "Claude Opus"), ("haiku", "Claude Haiku")] {
            push_unique_cli_model(&mut models, id, lbl, None);
        }
    }
    let efforts = ["low", "medium", "high", "xhigh", "max"].into_iter().map(str::to_owned).collect();
    (default_model, default_effort, models, efforts)
}

fn discover_gemini_dir(dir: &Path) -> (Option<String>, Vec<LocalCliModel>) {
    let settings = read_json_object(&dir.join("settings.json"))
        .or_else(|| read_json_object(&dir.join("config").join("settings.json")));
    let default_model = settings.as_ref().and_then(|m| {
        m.get("model").and_then(|v| {
            v.as_str().or_else(|| v.get("name").and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
        })
    });
    let mut models = Vec::new();
    if let Some(def) = &default_model {
        push_unique_cli_model(&mut models, def, def, None);
    }
    for id in ["gemini-2.5-pro", "gemini-2.5-flash", "gemini-2.5-flash-lite"] {
        push_unique_cli_model(&mut models, id, id, None);
    }
    (default_model, models)
}

fn discover_agy_dir(dir: &Path) -> (Option<String>, Option<String>, Vec<String>) {
    let settings = read_json_object(&dir.join("settings.json"));
    let default_model = settings.as_ref().and_then(|m| {
        m.get("model").or_else(|| m.get("defaultModel")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
    });
    let default_effort = settings.as_ref().and_then(|m| {
        m.get("effort").or_else(|| m.get("effortLevel")).or_else(|| m.get("reasoningEffort")).and_then(Value::as_str).and_then(normalize_reasoning_effort).map(str::to_owned)
    });
    let efforts = ["low", "medium", "high", "xhigh"].into_iter().map(str::to_owned).collect();
    (default_model, default_effort, efforts)
}

pub(super) async fn discover_local_clis(enrich: bool) -> Vec<LocalCliOption> {
    let path = augmented_cli_path();
    let home = home_dir();
    let mut out = Vec::new();
    for &(label, cmd) in ALLOWED_LOCAL_CLIS {
        let exe = find_executable(cmd, &path);
        let installed = exe.is_some();
        let mut opt = LocalCliOption {
            label,
            command: cmd,
            installed,
            path: exe.as_ref().map(|p| p.to_string_lossy().into_owned()),
            default_model: None,
            default_effort: None,
            models: Vec::new(),
            effort_levels: Vec::new(),
            supports_effort: matches!(cmd, "codex" | "claude" | "agy"),
        };
        if let Some(h) = &home {
            match cmd {
                "codex" => {
                    let (dm, de, ms, es) = discover_codex_dir(&h.join(".codex"));
                    opt.default_model = dm; opt.default_effort = de; opt.models = ms; opt.effort_levels = es;
                }
                "claude" => {
                    let (dm, de, ms, es) = discover_claude_dir(&h.join(".claude"));
                    opt.default_model = dm; opt.default_effort = de; opt.models = ms; opt.effort_levels = es;
                }
                "agy" => {
                    let (dm, de, es) = discover_agy_dir(&h.join(".agy"));
                    opt.default_model = dm; opt.default_effort = de; opt.effort_levels = es;
                    if enrich {
                        if let Some(ref exec) = exe {
                            let mut command = Command::new(exec);
                            command.arg("models").env("PATH", &path).stdin(Stdio::null()).kill_on_drop(true);
                            if let Ok(Ok(res)) = tokio::time::timeout(Duration::from_secs(10), command.output()).await {
                                if res.status.success() {
                                    let mut ms = parse_agy_models(&String::from_utf8_lossy(&res.stdout));
                                    if ms.is_empty() {
                                        ms = parse_agy_models(&String::from_utf8_lossy(&res.stderr));
                                    }
                                    if !ms.is_empty() {
                                        if let Ok(mut cache) = AGY_MODEL_EFFORTS.lock() {
                                            for m in &ms {
                                                if let Some(lv) = &m.effort_levels {
                                                    cache.insert(m.id.clone(), lv.clone());
                                                }
                                            }
                                        }
                                        opt.models = ms;
                                    }
                                }
                            }
                        }
                    }
                }
                "gemini" => {
                    let (dm, ms) = discover_gemini_dir(&h.join(".gemini"));
                    opt.default_model = dm; opt.models = ms;
                }
                "ollama" => {
                    if enrich {
                        if let Some(ref exec) = exe {
                            let mut command = Command::new(exec);
                            command.arg("list").env("PATH", &path).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
                            if let Ok(Ok(res)) = tokio::time::timeout(Duration::from_secs(2), command.output()).await {
                                if res.status.success() {
                                    opt.models = parse_ollama_list(&String::from_utf8_lossy(&res.stdout));
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        out.push(opt);
    }
    out
}

fn agy_allowed_efforts(base_model: &str) -> Vec<String> {
    if base_model.is_empty() {
        return Vec::new();
    }
    if let Ok(cache) = AGY_MODEL_EFFORTS.lock() {
        if let Some(levels) = cache.get(base_model) {
            return levels.clone();
        }
    }
    let lower = base_model.to_ascii_lowercase();
    if lower.contains("orchestrator") {
        Vec::new()
    } else if lower.starts_with("claude-") || lower.contains("carbon") {
        ["low", "medium", "high"].into_iter().map(str::to_owned).collect()
    } else {
        ["low", "medium", "high", "xhigh"].into_iter().map(str::to_owned).collect()
    }
}

fn clamp_effort(requested: &str, allowed: &[String]) -> Option<&'static str> {
    if allowed.is_empty() {
        return None;
    }
    let req = normalize_reasoning_effort(requested)?;
    if allowed.iter().any(|l| l == req) {
        return Some(req);
    }
    let rank = |l: &str| EFFORT_ORDER.iter().position(|&k| k == l).unwrap_or(usize::MAX);
    let req_rank = rank(req);
    allowed
        .iter()
        .filter_map(|l| normalize_reasoning_effort(l))
        .filter(|&l| rank(l) <= req_rank)
        .max_by_key(|&l| rank(l))
        .or_else(|| allowed.iter().filter_map(|l| normalize_reasoning_effort(l)).min_by_key(|&l| rank(l)))
}

fn is_transient_agy_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    let preflight = lower.contains("eligibility check failed")
        || lower.contains("loadcodeassist")
        || lower.contains("fetchavailablemodels");
    let drop = lower.contains(": eof")
        || lower.contains("unexpected eof")
        || lower.contains("connection reset")
        || lower.contains("broken pipe")
        || lower.contains("tls handshake timeout")
        || lower.contains("context deadline exceeded");
    preflight && drop
}

async fn read_error_tail(mut stderr: ChildStderr) -> std::io::Result<Vec<u8>> {
    let mut tail = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stderr.read(&mut chunk).await?;
        if n == 0 {
            return Ok(tail);
        }
        let excess = (tail.len() + n).saturating_sub(STDERR_LIMIT);
        tail.drain(..excess);
        tail.extend_from_slice(&chunk[..n]);
    }
}

async fn run_local_cli_once(
    exe: &Path,
    args: &[String],
    path: &OsStr,
    stdin_payload: &str,
    tx: Option<&mpsc::Sender<StreamEvt>>,
) -> Result<String, (bool /* retryable */, String)> {
    let mut command = Command::new(exe);
    command
        .args(args)
        .env("PATH", path)
        .stdin(if stdin_payload.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|err| {
        if args.iter().any(|a| a.starts_with("--print=")) && matches!(err.raw_os_error(), Some(7) | Some(206)) {
            return (false, "本地 CLI 命令行参数过长，请新建会话或关闭画布上下文后重试".into());
        }
        (false, format!("无法启动本地 CLI「{}」: {err}", exe.display()))
    })?;
    let stdin = child.stdin.take();
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let stderr_pipe = child.stderr.take().expect("piped stderr");
    let payload = stdin_payload.to_string();
    let mut stdout = Vec::new();
    let (write_res, (), stderr) = tokio::try_join!(
        async move {
            let res = if let Some(mut input) = stdin {
                input.write_all(payload.as_bytes()).await
            } else {
                Ok(())
            };
            Ok::<std::io::Result<()>, (bool, String)>(res)
        },
        async {
            let mut buf = [0u8; 2048];
            let mut emitted = 0usize;
            loop {
                let n = stdout_pipe.read(&mut buf).await.map_err(|e| (false, e.to_string()))?;
                if n == 0 {
                    break;
                }
                stdout.extend_from_slice(&buf[..n]);
                if stdout.len() > RESPONSE_LIMIT {
                    return Err((false, "本地 CLI 回复超过 1MB 上限".into()));
                }
                if let Some(tx) = tx {
                    let slice = &stdout[emitted..];
                    match std::str::from_utf8(slice) {
                        Ok(valid) if !valid.is_empty() => {
                            let _ = tx.send(StreamEvt::Delta(valid.to_string())).await;
                            emitted = stdout.len();
                        }
                        Err(err) if err.valid_up_to() > 0 => {
                            if let Ok(valid) = std::str::from_utf8(&slice[..err.valid_up_to()]) {
                                let _ = tx.send(StreamEvt::Delta(valid.to_string())).await;
                            }
                            emitted += err.valid_up_to();
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        },
        async {
            read_error_tail(stderr_pipe).await.map_err(|e| (false, e.to_string()))
        }
    )?;
    let status = child.wait().await.map_err(|e| (false, e.to_string()))?;
    if !status.success() {
        let err_text = String::from_utf8_lossy(&stderr).trim().to_string();
        let stdout_empty = String::from_utf8_lossy(&stdout).trim().is_empty();
        let retryable = stdout_empty && is_transient_agy_error(&err_text);
        return Err((retryable, format!("本地 CLI 退出（{status}）: {}", err_text.chars().take(400).collect::<String>())));
    }
    write_res.map_err(|e| (false, e.to_string()))?;
    let reply = String::from_utf8_lossy(&stdout).trim().to_string();
    if reply.is_empty() {
        return Err((false, "本地 CLI 未返回任何内容，请检查登录状态与模型配置".into()));
    }
    Ok(reply)
}

pub(super) async fn run_local_cli(
    raw_cmd: &str,
    model: &str,
    effort: &str,
    prompt: &str,
    tx: Option<&mpsc::Sender<StreamEvt>>,
) -> Result<String, String> {
    let (_, tool) = canonical_local_cli(raw_cmd)
        .ok_or_else(|| "不支持的本地 CLI 命令；仅允许白名单：codex / claude / agy / gemini / ollama".to_string())?;
    let path = augmented_cli_path();
    let exe = find_executable(tool, &path)
        .ok_or_else(|| format!("服务端未找到本地 CLI「{tool}」"))?;
    let model = model.trim();
    let effort = normalize_reasoning_effort(effort).unwrap_or_default();

    let mut args: Vec<String> = Vec::new();
    let mut stdin_payload = prompt.to_string();
    match tool {
        "codex" => {
            args.push("exec".into());
            if !model.is_empty() {
                args.extend(["-m".into(), model.to_owned()]);
            }
            if !effort.is_empty() {
                args.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
            }
            args.extend(["--sandbox".into(), "read-only".into(), "--skip-git-repo-check".into(), "-".into()]);
        }
        "claude" => {
            args.extend(["-p".into(), "--tools".into(), String::new(), "--strict-mcp-config".into()]);
            if !model.is_empty() {
                args.extend(["--model".into(), model.to_owned()]);
            }
            if !effort.is_empty() {
                args.extend(["--effort".into(), effort.to_owned()]);
            }
        }
        "agy" => {
            let (base_model, suffix_effort) = split_agy_model_effort(model);
            args.extend(["--disable-slash-commands".into(), "--output-format".into(), "text".into(), "--sandbox".into()]);
            if !base_model.is_empty() {
                args.extend(["--model".into(), base_model.to_owned()]);
            }
            let req_effort = if !effort.is_empty() { effort } else { suffix_effort.unwrap_or_default() };
            if !req_effort.is_empty() {
                let allowed = agy_allowed_efforts(base_model);
                if let Some(clamped) = clamp_effort(req_effort, &allowed) {
                    args.extend(["--effort".into(), clamped.to_owned()]);
                }
            }
            args.push(format!("--print={prompt}"));
            stdin_payload.clear();
        }
        "gemini" => {
            args.extend(["--approval-mode".into(), "default".into(), "-p".into(), "Respond to the input on stdin.".into()]);
            if !model.is_empty() {
                args.extend(["-m".into(), model.to_owned()]);
            }
        }
        "ollama" => {
            let m = if model.is_empty() { "qwen2.5-coder:7b" } else { model };
            args.extend(["run".into(), m.to_owned()]);
        }
        _ => return Err("不支持的本地 CLI".into()),
    }

    let max_attempts = if tool == "agy" { 3 } else { 1 };
    let fut = async {
        for attempt in 1..=max_attempts {
            match run_local_cli_once(&exe, &args, &path, &stdin_payload, tx).await {
                Ok(text) => return Ok(text),
                Err((true, _)) if attempt < max_attempts => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                Err((_, msg)) => return Err(msg),
            }
        }
        Err("本地 CLI 执行失败".into())
    };
    tokio::time::timeout(CLI_TIMEOUT, fut)
        .await
        .map_err(|_| "本地 CLI 执行超时（180 秒）".to_string())?
}

