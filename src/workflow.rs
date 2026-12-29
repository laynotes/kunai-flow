use serde_json::{json, Map, Value};

fn as_str(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// 解析 GitHub Actions 风格 YAML（也兼容顶层 steps 格式）为内部工作流规格
pub fn yaml_to_spec(yaml: &str) -> Result<Value, String> {
    if yaml.len() > 256 * 1024 { return Err("YAML 内容过大（上限 256KB）".into()); }
    let yv: serde_yaml::Value = serde_yaml::from_str(yaml).map_err(|e| format!("YAML 语法错误: {e}"))?;
    let v: Value = serde_json::to_value(yv).map_err(|e| format!("YAML 转换失败: {e}"))?;
    let obj = v.as_object().ok_or("YAML 顶层必须是对象（映射）")?;

    let name = obj.get("name").and_then(as_str).unwrap_or_else(|| "导入的工作流".into());
    let mut steps_raw: Vec<Value> = Vec::new();
    if let Some(arr) = obj.get("steps").and_then(|s| s.as_array()) {
        steps_raw.extend(arr.clone());
    } else if let Some(jobs) = obj.get("jobs").and_then(|j| j.as_object()) {
        if jobs.is_empty() { return Err("jobs 不能为空".into()); }
        let mut keys: Vec<&String> = jobs.keys().collect();
        keys.sort();
        for k in keys {
            let jsteps = jobs[k].get("steps").and_then(|s| s.as_array())
                .ok_or_else(|| format!("job「{k}」缺少 steps 数组"))?;
            steps_raw.extend(jsteps.clone());
        }
    } else {
        return Err("YAML 需要包含 jobs.<名称>.steps 或顶层 steps".into());
    }

    if steps_raw.is_empty() { return Err("工作流至少需要一个 step".into()); }

    let mut steps = Vec::new();
    for (idx, st) in steps_raw.iter().enumerate() {
        let o = st.as_object().ok_or_else(|| format!("第 {} 个 step 不是对象", idx + 1))?;
        let uses_kind = o.get("uses").and_then(as_str);
        let native_kind = o.get("kind").and_then(as_str);
        let kind = if let Some(nk) = native_kind {
            nk
        } else if let Some(u) = uses_kind {
            match u.trim_start_matches("kunai/") {
                "deploy" => "deploy".to_string(),
                "health-check" | "health_check" => "health_check".to_string(),
                "api-test" | "api_test" | "run_tests" => "run_tests".to_string(),
                "ai-test" | "ai_api_test" => "ai_api_test".to_string(),
                "remote-action" | "remote_action" => "remote_action".to_string(),
                "ui-test" | "ui_test" => "ui_test".to_string(),
                "approval" | "approval-gate" => "approval".to_string(),
                "upload" | "sftp-upload" | "ftp-upload" => "upload".to_string(),
                other => return Err(format!("第 {} 个 step 使用了暂不支持的 uses「{other}」。支持：deploy / health-check / api-test / ai-test / remote-action / ui-test，或直接用 run 执行脚本", idx + 1)),
            }
        } else {
            "shell".to_string()
        };

        let with = o.get("with").cloned().unwrap_or(json!({}));
        let wstr = |k: &str| with.get(k).and_then(as_str);
        let run_cmd = o.get("cmd").and_then(as_str).or_else(|| o.get("run").and_then(as_str));

        let group = o.get("group").and_then(as_str).or_else(|| wstr("group"));
        let mut step = Map::new();
        let default_name = run_cmd.clone().unwrap_or_else(|| kind.clone());
        step.insert("name".into(), Value::String(o.get("name").and_then(as_str).unwrap_or(default_name)));
        step.insert("kind".into(), Value::String(kind.clone()));

        match kind.as_str() {
            "shell" | "deploy" => {
                let c = run_cmd.or_else(|| wstr("cmd")).or_else(|| wstr("script"))
                    .ok_or_else(|| format!("第 {} 个 step（{}）缺少 run 命令", idx + 1, kind))?;
                step.insert("cmd".into(), Value::String(c));
                if let Some(sh) = o.get("shell").and_then(as_str).or_else(|| wstr("shell")) {
                    step.insert("shell".into(), Value::String(sh));
                }
            }
            "remote_action" => {
                let aid = o.get("action_id").and_then(as_str).or_else(|| wstr("action_id"))
                    .ok_or_else(|| format!("第 {} 个 remote-action 缺少 action_id", idx + 1))?;
                step.insert("action_id".into(), Value::String(aid));
                let mut pp = Map::new();
                if let Some(wo) = with.as_object() {
                    for (k, v) in wo {
                        if k != "action_id" && k != "group" {
                            pp.insert(k.clone(), v.clone());
                        }
                    }
                }
                if let Some(explicit) = o.get("plugin_params").or_else(|| o.get("pluginParams")).and_then(|v| v.as_object()) {
                    for (k, v) in explicit { pp.insert(k.clone(), v.clone()); }
                }
                if !pp.is_empty() {
                    step.insert("plugin_params".into(), Value::Object(pp));
                }
            }
            "health_check" => {
                if let Some(u) = o.get("base_url").and_then(as_str).or_else(|| wstr("url")).or_else(|| wstr("base_url")) {
                    step.insert("base_url".into(), Value::String(u));
                }
                if let Some(sv) = with.get("services").or_else(|| o.get("services")) {
                    let arr: Vec<String> = if let Some(s) = sv.as_str() {
                        s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
                    } else { serde_json::from_value(sv.clone()).unwrap_or_default() };
                    step.insert("services".into(), json!(arr));
                }
            }
            "run_tests" => {
                if let Some(u) = o.get("base_url").and_then(as_str).or_else(|| wstr("base_url")).or_else(|| wstr("url")) {
                    step.insert("base_url".into(), Value::String(u));
                }
            }
            "ai_api_test" => {
                step.insert("openapi".into(), Value::String(o.get("openapi").and_then(as_str).or_else(|| wstr("openapi")).unwrap_or_else(|| "openapi.json".into())));
                if let Some(u) = o.get("base_url").and_then(as_str).or_else(|| wstr("base_url")) {
                    step.insert("base_url".into(), Value::String(u));
                }
            }
            "approval" => {
                if let Some(v) = o.get("approvers").or_else(|| with.get("approvers")) {
                    let arr: Vec<String> = if let Some(s) = v.as_str() {
                        s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
                    } else { serde_json::from_value(v.clone()).unwrap_or_default() };
                    if !arr.is_empty() { step.insert("approvers".into(), json!(arr)); }
                }
            }
            "ui_test" => {
                let s = o.get("script").and_then(as_str).or_else(|| wstr("script")).ok_or_else(|| format!("第 {} 个 ui-test 缺少 script", idx + 1))?;
                step.insert("script".into(), Value::String(s));
            }
            "upload" => {
                let sid = o.get("server_id").and_then(as_str).or_else(|| wstr("server_id"))
                    .ok_or_else(|| format!("第 {} 个 upload 步骤缺少 server_id", idx + 1))?;
                step.insert("server_id".into(), Value::String(sid));
                if let Some(l) = o.get("local").and_then(as_str).or_else(|| wstr("local")) { step.insert("local".into(), Value::String(l)); }
                if let Some(r) = o.get("remote_dir").and_then(as_str).or_else(|| wstr("remote_dir")) { step.insert("remote_dir".into(), Value::String(r)); }
            }
            other => return Err(format!("第 {} 个 step 的 kind「{other}」不合法", idx + 1)),
        }
        if let Some(g) = group { step.insert("group".into(), Value::String(g)); }
        if let Some(idv) = o.get("id").and_then(as_str) { step.insert("id".into(), Value::String(idv)); }
        if let Some(nx) = o.get("next") {
            let arr: Vec<String> = if let Some(s) = nx.as_str() { vec![s.to_string()] } else { serde_json::from_value(nx.clone()).unwrap_or_default() };
            step.insert("next".into(), json!(arr));
        }
        if let Some(c) = o.get("if").and_then(as_str).or_else(|| o.get("condition").and_then(as_str)) {
            step.insert("if".into(), Value::String(crate::dag::normalize_condition(&c)));
        }
        if let Some(t) = o.get("timeout").or_else(|| o.get("timeout_secs")).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))) {
            step.insert("timeout".into(), json!(t));
        }
        if let Some(r) = o.get("retries").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))) {
            if r > 0 { step.insert("retries".into(), json!(r)); }
        }
        if o.get("continueOnError").or_else(|| o.get("continue-on-error")).and_then(|v| v.as_bool()).unwrap_or(false) {
            step.insert("continueOnError".into(), json!(true));
        }
        steps.push(Value::Object(step));
    }

    let mut out = Map::new();
    out.insert("name".into(), Value::String(name));
    out.insert("steps".into(), Value::Array(steps));
    out.insert("toolchain".into(), obj.get("toolchain").cloned().unwrap_or(json!({})));
    out.insert("env".into(), obj.get("env").cloned().unwrap_or(json!({})));
    out.insert("artifacts".into(), obj.get("artifacts").cloned().unwrap_or(json!([])));
    out.insert("inputs".into(), json!(yaml_dispatch_inputs(yaml)));
    Ok(Value::Object(out))
}


/// 仓库 workflow 的一个 job 实例（matrix 展开后）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkflowJob {
    pub key: String,      // 实例 key：无 matrix 时= job key；有 matrix 时如 build[linux]
    #[serde(default)]
    pub job_key: String,  // 原始 job key（编辑器保存的 jobs_json 只有 key，没有 job_key）
    pub name: String,
    pub steps: Vec<Value>,
    pub toolchain: Value,
    pub env: Value,
    pub artifacts: Value,
    #[serde(default, alias = "target_kind")]
    pub target: String,
    #[serde(default, alias = "target_server")]
    pub server: String,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_mode: Option<String>,
}

pub fn normalize_checkout_mode_opt(raw: Option<&str>) -> Option<String> {
    match raw.map(str::trim).map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("server") => Some("server".into()),
        Some("node") | Some("agent") => Some("node".into()),
        _ => None,
    }
}

fn matrix_sub_str(s: &str, vars: &[(String, String)]) -> String {
    let mut out = s.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("${{{{ matrix.{k} }}}}"), v);
        out = out.replace(&format!("${{{{matrix.{k}}}}}"), v);
        out = out.replace(&format!("${{ matrix.{k} }}"), v);
        out = out.replace(&format!("${{matrix.{k}}}"), v);
    }
    out
}

fn matrix_sub_val(v: &Value, vars: &[(String, String)]) -> Value {
    match v {
        Value::String(s) => Value::String(matrix_sub_str(s, vars)),
        Value::Array(a) => Value::Array(a.iter().map(|x| matrix_sub_val(x, vars)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), matrix_sub_val(x, vars))).collect()),
        _ => v.clone(),
    }
}

fn yaml_as_str(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn yaml_workflow_name(yaml: &str) -> Option<String> {
    let yv: serde_yaml::Value = serde_yaml::from_str(yaml).ok()?;
    let v: Value = serde_json::to_value(yv).ok()?;
    v.get("name").and_then(yaml_as_str)
}

/// 解析仓库 workflow 文件（GitHub Actions 风格）：
/// - 顶层 `jobs:` 每个 key 一个 job，支持 `strategy.matrix`（展开为多个实例）和 `needs`（顺序由调度层处理）
/// - 每个 job 可写 `target` / `server`；`toolchain`/`env`/`artifacts` 顶层默认、job 覆盖
/// - 旧格式（顶层 `steps:`）回退为单个隐式 job
pub fn yaml_to_workflow_jobs(yaml: &str) -> Result<Vec<WorkflowJob>, String> {
    if yaml.len() > 256 * 1024 { return Err("YAML 内容过大（上限 256KB）".into()); }
    let yv: serde_yaml::Value = serde_yaml::from_str(yaml).map_err(|e| format!("YAML 语法错误: {e}"))?;
    let v: Value = serde_json::to_value(yv).map_err(|e| format!("YAML 转换失败: {e}"))?;
    let obj = v.as_object().ok_or("YAML 顶层必须是对象（映射）")?;

    if let Some(jobs) = obj.get("jobs").and_then(|j| j.as_object()) {
        if !jobs.is_empty() {
            let single = jobs.len() == 1;
            let mut out: Vec<WorkflowJob> = Vec::new();
            let mut base_deps: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
            let mut expanded_by_base: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
            for (jk, jv) in jobs {
                let j = jv.as_object().ok_or_else(|| format!("job「{jk}」必须是对象"))?;
                let deps: Vec<String> = match j.get("needs") {
                    Some(Value::Array(a)) => a.iter().filter_map(yaml_as_str).collect(),
                    Some(v) => yaml_as_str(v).into_iter().collect(),
                    None => Vec::new(),
                };
                base_deps.insert(jk.clone(), deps);
                expanded_by_base.insert(jk.clone(), Vec::new());
                let base_steps = j.get("steps").cloned().ok_or_else(|| format!("job「{jk}」缺少 steps 数组"))?;
                let job_name = j.get("name").and_then(yaml_as_str)
                    .or_else(|| if single { obj.get("name").and_then(yaml_as_str) } else { None })
                    .unwrap_or_else(|| jk.clone());
                // 用现有 yaml_to_spec 规范化 steps（兼容 run / uses / kind 等写法）
                let mut base = Map::new();
                base.insert("name".into(), json!(job_name));
                base.insert("steps".into(), base_steps);
                for k in ["toolchain", "env", "artifacts"] {
                    if let Some(x) = j.get(k).or_else(|| obj.get(k)) { base.insert(k.into(), x.clone()); }
                }
                let base_yaml = serde_yaml::to_string(&Value::Object(base)).map_err(|e| e.to_string())?;
                let spec = yaml_to_spec(&base_yaml).map_err(|e| format!("job「{jk}」解析失败: {e}"))?;
                let steps_val = spec.get("steps").cloned().unwrap_or(json!([]));
                let toolchain = spec.get("toolchain").cloned().unwrap_or(json!({}));
                let env = spec.get("env").cloned().unwrap_or(json!({}));
                let artifacts = spec.get("artifacts").cloned().unwrap_or(json!([]));

                // matrix 展开
                let matrix = j.get("strategy").and_then(|s| s.get("matrix")).and_then(|m| m.as_object());
                let mut combos: Vec<Vec<(String, String)>> = vec![Vec::new()];
                let mut matrix_keys: Vec<String> = Vec::new();
                if let Some(m) = matrix {
                    for (k, arrv) in m {
                        if k == "include" || k == "exclude" { continue; }
                        if let Some(arr) = arrv.as_array().filter(|a| !a.is_empty()) {
                            matrix_keys.push(k.clone());
                            let vals: Vec<String> = arr.iter().map(|x| match x { Value::String(s) => s.clone(), o => o.to_string() }).collect();
                            let mut next = Vec::new();
                            for c in &combos {
                                for val in &vals {
                                    let mut n = c.clone();
                                    n.push((k.clone(), val.clone()));
                                    next.push(n);
                                }
                            }
                            combos = next;
                        }
                    }
                    if let Some(inc) = m.get("include").and_then(|x| x.as_array()) {
                        for ent in inc {
                            let Some(eo) = ent.as_object() else { continue };
                            let pairs: Vec<(String, String)> = eo.iter().filter_map(|(k, v)| match v {
                                Value::String(s) => Some((k.clone(), s.clone())),
                                Value::Bool(b) => Some((k.clone(), b.to_string())),
                                Value::Number(n) => Some((k.clone(), n.to_string())),
                                _ => None,
                            }).collect();
                            // 匹配已有 combo 时合并覆盖，否则新增 combo
                            let mut matched = false;
                            for c in combos.iter_mut() {
                                let ok = matrix_keys.iter().all(|mk| {
                                    let a = c.iter().find(|(k, _)| k == mk).map(|(_, v)| v);
                                    let b = pairs.iter().find(|(k, _)| k == mk).map(|(_, v)| v);
                                    b.is_none() || a == b
                                });
                                if ok && !c.is_empty() {
                                    for (k, val) in &pairs {
                                        if let Some(pos) = c.iter().position(|(ck, _)| ck == k) { c[pos].1 = val.clone(); }
                                        else { c.push((k.clone(), val.clone())); }
                                    }
                                    matched = true;
                                }
                            }
                            if !matched { combos.push(pairs); }
                        }
                    }
                }
                let has_matrix = matrix.is_some();
                let job_checkout = j.get("checkout").and_then(|v| v.as_bool());
                let job_checkout_mode = j
                    .get("checkout_mode")
                    .or_else(|| j.get("checkout-mode"))
                    .or_else(|| obj.get("checkout_mode"))
                    .or_else(|| obj.get("checkout-mode"))
                    .and_then(|v| v.as_str())
                    .and_then(|s| normalize_checkout_mode_opt(Some(s)));
                let get_t = |name: &str, combo: &Vec<(String, String)>| -> String {
                    combo.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
                        .or_else(|| j.get(name).and_then(yaml_as_str))
                        .or_else(|| obj.get(name).and_then(yaml_as_str))
                        .unwrap_or_default()
                };
                for combo in &combos {
                    let vars: Vec<(String, String)> = combo.iter().filter(|(k, _)| matrix_keys.contains(k)).cloned().collect();
                    let name = matrix_sub_str(&job_name, &vars);
                    let steps_sub = matrix_sub_val(&steps_val, &vars);
                    let key = if has_matrix {
                        format!("{}[{}]", jk, vars.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>().join(","))
                    } else { jk.clone() };
                    expanded_by_base.entry(jk.clone()).or_default().push(key.clone());
                    let mut target = get_t("target", combo);
                    let mut server = get_t("server", combo);
                    if target.is_empty() {
                        if let Some(ro) = j.get("runs-on") {
                            match ro {
                                Value::Array(arr) => {
                                    let raw_labels: Vec<String> = arr.iter().filter_map(yaml_as_str).map(|s| matrix_sub_str(&s, &vars)).collect();
                                    let labels: Vec<String> = raw_labels.into_iter().filter(|s| !s.eq_ignore_ascii_case("self-hosted")).collect();
                                    if !labels.is_empty() {
                                        target = "agent".into();
                                        if server.is_empty() { server = format!("label:{}", labels.join(",")); }
                                    } else {
                                        target = "agent".into();
                                    }
                                }
                                Value::String(s) => {
                                    let rs = matrix_sub_str(s, &vars).trim().to_string();
                                    if matches!(rs.as_str(), "local" | "docker" | "ssh" | "remote" | "agent") {
                                        target = rs;
                                    } else if !rs.is_empty() {
                                        target = "agent".into();
                                        if server.is_empty() { server = format!("label:{rs}"); }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    out.push(WorkflowJob {
                        key, job_key: jk.clone(), name,
                        steps: steps_sub.as_array().cloned().unwrap_or_default(),
                        toolchain: toolchain.clone(), env: env.clone(), artifacts: artifacts.clone(),
                        target, server, needs: Vec::new(),
                        checkout: job_checkout,
                        checkout_mode: job_checkout_mode.clone(),
                    });
                }
            }
            // 将 base job 的 needs 展开到所有实例 key
            for job in &mut out {
                if let Some(raw) = base_deps.get(&job.job_key) {
                    let mut ex: Vec<String> = Vec::new();
                    for n in raw {
                        if let Some(keys) = expanded_by_base.get(n) {
                            for k in keys { if !ex.contains(k) { ex.push(k.clone()); } }
                        } else if !ex.contains(n) { ex.push(n.clone()); }
                    }
                    job.needs = ex;
                }
            }
            return Ok(out);
        }
    }

    // 兼容旧格式：顶层 steps / jobs（把 jobs 视为一条步骤链）
    let spec = yaml_to_spec(yaml)?;
    let name = spec.get("name").and_then(yaml_as_str).unwrap_or_else(|| "工作流".into());
    Ok(vec![WorkflowJob {
        key: String::new(), job_key: String::new(), name,
        steps: spec.get("steps").and_then(|v| v.as_array()).cloned().unwrap_or_default(),
        toolchain: spec.get("toolchain").cloned().unwrap_or(json!({})),
        env: spec.get("env").cloned().unwrap_or(json!({})),
        artifacts: spec.get("artifacts").cloned().unwrap_or(json!([])),
        target: obj.get("target").and_then(yaml_as_str).unwrap_or_default(),
        server: obj.get("server").and_then(yaml_as_str).unwrap_or_default(),
        needs: Vec::new(),
        checkout: None,
        checkout_mode: obj
            .get("checkout_mode")
            .or_else(|| obj.get("checkout-mode"))
            .and_then(|v| v.as_str())
            .and_then(|s| normalize_checkout_mode_opt(Some(s))),
    }])
}

/// 将多条 job 定义（含 key/needs/target/server/toolchain/env/artifacts/steps）序列化为 GitHub 风格 YAML
/// inputs 为手动触发参数定义（写入 `on.workflow_dispatch.inputs`）
pub fn jobs_to_yaml(name: &str, jobs: &[Value], inputs: &[Value]) -> Result<String, String> {
    let mut jobs_map = Map::new();
    for (idx, j) in jobs.iter().enumerate() {
        let key = j.get("key").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
            .map(|s| s.to_string()).unwrap_or_else(|| format!("job-{}", idx + 1));
        let single = json!({
            "name": j.get("name").and_then(|v| v.as_str()).unwrap_or(&key),
            "steps": j.get("steps").cloned().unwrap_or(json!([])),
            "toolchain": j.get("toolchain").cloned().unwrap_or(json!({})),
            "env": j.get("env").cloned().unwrap_or(json!({})),
            "artifacts": j.get("artifacts").cloned().unwrap_or(json!([])),
            "target": j.get("target").and_then(|v| v.as_str()).unwrap_or("local")
        });
        let y = spec_to_yaml(&single)?;
        let yv: serde_yaml::Value = serde_yaml::from_str(&y).map_err(|e| e.to_string())?;
        let vj: Value = serde_json::to_value(yv).map_err(|e| e.to_string())?;
        let steps_y = vj.get("jobs").and_then(|m| m.get("workflow")).and_then(|w| w.get("steps")).cloned().unwrap_or(json!([]));
        let mut jm = Map::new();
        jm.insert("name".into(), json!(j.get("name").and_then(|v| v.as_str()).unwrap_or(&key)));
        if let Some(t) = j.get("target").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { jm.insert("target".into(), json!(t)); }
        if let Some(sv) = j.get("server").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { jm.insert("server".into(), json!(sv)); }
        if let Some(needs) = j.get("needs").and_then(|n| n.as_array()).filter(|a| !a.is_empty()) { jm.insert("needs".into(), Value::Array(needs.clone())); }
        if let Some(c) = j.get("checkout").and_then(|v| v.as_bool()) { jm.insert("checkout".into(), json!(c)); }
        if let Some(cm) = normalize_checkout_mode_opt(j.get("checkout_mode").and_then(|v| v.as_str())) {
            jm.insert("checkout_mode".into(), json!(cm));
        }
        if let Some(tc) = j.get("toolchain").and_then(|t| t.as_object()).filter(|m| !m.is_empty()) { jm.insert("toolchain".into(), Value::Object(tc.clone())); }
        if let Some(env) = j.get("env").and_then(|t| t.as_object()).filter(|m| !m.is_empty()) { jm.insert("env".into(), Value::Object(env.clone())); }
        if let Some(arts) = j.get("artifacts").and_then(|a| a.as_array()).filter(|a| !a.is_empty()) { jm.insert("artifacts".into(), Value::Array(arts.clone())); }
        jm.insert("steps".into(), steps_y);
        jobs_map.insert(key, Value::Object(jm));
    }
    let mut doc = Map::new();
    doc.insert("name".into(), json!(if name.trim().is_empty() { "workflow" } else { name }));
    doc.insert("jobs".into(), Value::Object(jobs_map));
    to_yaml_doc(&doc, inputs)
}

/// 内部工作流规格转 GitHub Actions 风格 YAML
pub fn spec_to_yaml(spec: &Value) -> Result<String, String> {
    let name = spec.get("name").and_then(|v| v.as_str()).unwrap_or("kunai-flow workflow");
    let spec_inputs = spec.get("inputs").and_then(|v| validate_inputs(v).ok()).unwrap_or_default();
    let mut doc = Map::new();
    doc.insert("name".into(), json!(name));
    if let Some(env) = spec.get("env").and_then(|v| v.as_object()).filter(|m| !m.is_empty()) {
        doc.insert("env".into(), Value::Object(env.clone()));
    }
    if let Some(tc) = spec.get("toolchain").and_then(|v| v.as_object()).filter(|m| !m.is_empty()) {
        doc.insert("toolchain".into(), Value::Object(tc.clone()));
    }
    if let Some(arts) = spec.get("artifacts").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
        doc.insert("artifacts".into(), Value::Array(arts.clone()));
    }

    let mut ysteps = Vec::new();
    if let Some(arr) = spec.get("steps").and_then(|s| s.as_array()) {
        for s in arr {
            let kind = s.get("kind").and_then(|v| v.as_str()).unwrap_or("shell");
            let name = s.get("name").and_then(|v| v.as_str()).unwrap_or(kind);
            let mut y = Map::new();
            if let Some(id) = s.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { y.insert("id".into(), json!(id)); }
            y.insert("name".into(), json!(name));
            if let Some(c) = s.get("if_expr").or_else(|| s.get("if")).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { y.insert("if".into(), json!(c)); }
            if let Some(t) = s.get("timeout_secs").or_else(|| s.get("timeout")).and_then(|v| v.as_i64()).filter(|t| *t > 0) { y.insert("timeout".into(), json!(t)); }
            if let Some(r) = s.get("retries").and_then(|v| v.as_i64()).filter(|r| *r > 0) { y.insert("retries".into(), json!(r)); }
            if s.get("continue_on_error").or_else(|| s.get("continueOnError")).and_then(|v| v.as_bool()).unwrap_or(false) { y.insert("continueOnError".into(), json!(true)); }
            let mut with = Map::new();
            match kind {
                "shell" => {
                    y.insert("run".into(), json!(s.get("cmd").and_then(|v| v.as_str()).unwrap_or("")));
                    if let Some(sh) = s.get("shell").and_then(|v| v.as_str()).filter(|x| !x.is_empty()) {
                        y.insert("shell".into(), json!(sh));
                    }
                }
                "deploy" => {
                    y.insert("uses".into(), json!("deploy"));
                    with.insert("cmd".into(), json!(s.get("cmd").and_then(|v| v.as_str()).unwrap_or("")));
                    if let Some(sh) = s.get("shell").and_then(|v| v.as_str()).filter(|x| !x.is_empty()) {
                        y.insert("shell".into(), json!(sh));
                    }
                }
                "health_check" => {
                    y.insert("uses".into(), json!("health-check"));
                    if let Some(u) = s.get("base_url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { with.insert("url".into(), json!(u)); }
                    if let Some(sv) = s.get("services").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) { with.insert("services".into(), Value::Array(sv.clone())); }
                }
                "run_tests" => {
                    y.insert("uses".into(), json!("api-test"));
                    if let Some(u) = s.get("base_url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { with.insert("base_url".into(), json!(u)); }
                }
                "ai_api_test" => {
                    y.insert("uses".into(), json!("ai-test"));
                    with.insert("openapi".into(), json!(s.get("openapi").and_then(|v| v.as_str()).unwrap_or("openapi.json")));
                    if let Some(u) = s.get("base_url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { with.insert("base_url".into(), json!(u)); }
                }
                "remote_action" => {
                    y.insert("uses".into(), json!("remote-action"));
                    with.insert("action_id".into(), json!(s.get("action_id").and_then(|v| v.as_str()).unwrap_or("")));
                    if let Some(pp) = s.get("plugin_params").or_else(|| s.get("pluginParams")).and_then(|v| v.as_object()) {
                        for (k, v) in pp {
                            if k != "action_id" && k != "group" { with.insert(k.clone(), v.clone()); }
                        }
                    }
                }
                "ui_test" => {
                    y.insert("uses".into(), json!("ui-test"));
                    with.insert("script".into(), json!(s.get("script").and_then(|v| v.as_str()).unwrap_or("")));
                }
                "approval" => {
                    y.insert("uses".into(), json!("approval"));
                    if let Some(a) = s.get("approvers").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) { with.insert("approvers".into(), Value::Array(a.clone())); }
                }
                "upload" => {
                    y.insert("uses".into(), json!("kunai/upload"));
                    with.insert("server_id".into(), json!(s.get("server_id").and_then(|v| v.as_str()).unwrap_or("")));
                    if let Some(l) = s.get("local").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { with.insert("local".into(), json!(l)); }
                    if let Some(r) = s.get("remote_dir").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { with.insert("remote_dir".into(), json!(r)); }
                }
                other => return Err(format!("不支持的 kind: {other}")),
            }
            if !with.is_empty() { y.insert("with".into(), Value::Object(with)); }
            if let Some(g) = s.get("group").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                y.insert("group".into(), json!(g));
            }
            if let Some(nx) = s.get("next").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) { y.insert("next".into(), Value::Array(nx.clone())); }
            ysteps.push(Value::Object(y));
        }
    }

    let runs_on = spec.get("target").and_then(|v| v.as_str()).unwrap_or("local");
    doc.insert("jobs".into(), json!({
        "workflow": { "runs-on": runs_on, "steps": ysteps }
    }));
    to_yaml_doc(&doc, &spec_inputs)
}

// ---------------------------------------------------------------------------
// 手动触发参数（workflow_dispatch.inputs）
// 存储模型：pipeline.inputs_json = [{ key, label, type, widget?, options?, default, required?, placeholder?, help? }]
// type: text | textarea | number | boolean | choice；choice 的 widget: select(默认) | radio
// ---------------------------------------------------------------------------

fn scalar_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn valid_input_key(key: &str) -> bool {
    let mut cs = key.chars();
    let ok_first = matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_');
    ok_first && key.len() <= 64 && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 规范化并校验手动触发参数定义数组。
pub fn validate_inputs(raw: &Value) -> Result<Vec<Value>, String> {
    let arr = match raw {
        Value::Null => return Ok(Vec::new()),
        Value::Array(a) => a,
        _ => return Err("inputs 必须是数组".into()),
    };
    let mut out: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (idx, it) in arr.iter().enumerate() {
        let o = it.as_object().ok_or_else(|| format!("第 {} 个触发参数不是对象", idx + 1))?;
        let key = o.get("key").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if key.is_empty() { return Err(format!("第 {} 个触发参数缺少 key", idx + 1)); }
        if !valid_input_key(&key) {
            return Err(format!("触发参数 key「{key}」不合法：需以字母或下划线开头，仅含字母/数字/下划线，不超过 64 个字符"));
        }
        if key.eq_ignore_ascii_case("branch") {
            return Err("触发参数 key「branch」为保留字（构建分支已单独选择），请换一个名称".into());
        }
        if !seen.insert(key.clone()) { return Err(format!("触发参数 key「{key}」重复")); }
        let label = o.get("label").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            .unwrap_or_else(|| key.clone());
        let raw_ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("text").trim().to_lowercase();
        let ty = match raw_ty.as_str() {
            "" | "text" | "string" => "text",
            "textarea" | "multiline" => "textarea",
            "number" | "numeric" => "number",
            "boolean" | "bool" | "checkbox" => "boolean",
            "choice" | "select" | "radio" | "enum" => "choice",
            other => return Err(format!("触发参数「{key}」的类型「{other}」不支持（支持 text / textarea / number / boolean / choice）")),
        };
        let mut m = Map::new();
        m.insert("key".into(), json!(key));
        m.insert("label".into(), json!(label));
        m.insert("type".into(), json!(ty));
        let mut options: Vec<String> = Vec::new();
        if ty == "choice" {
            match o.get("options") {
                Some(Value::Array(a)) => {
                    for x in a {
                        let s = scalar_to_string(x).trim().to_string();
                        if !s.is_empty() && !options.contains(&s) { options.push(s); }
                    }
                }
                Some(Value::String(s)) => {
                    for x in s.split([',', '\n']) {
                        let t = x.trim().to_string();
                        if !t.is_empty() && !options.contains(&t) { options.push(t); }
                    }
                }
                _ => {}
            }
            if options.is_empty() { return Err(format!("触发参数「{key}」是单选项，至少需要一个选项")); }
            let widget = match o.get("widget").and_then(|v| v.as_str()).unwrap_or("select").trim().to_lowercase().as_str() {
                "radio" => "radio",
                _ => "select",
            };
            m.insert("widget".into(), json!(widget));
            m.insert("options".into(), json!(options));
        }
        let default_raw = match o.get("default") {
            Some(v) if !v.is_null() => scalar_to_string(v),
            _ => String::new(),
        };
        match ty {
            "boolean" => {
                let d = default_raw.trim().to_lowercase();
                let d = if matches!(d.as_str(), "true" | "1" | "yes" | "on") { "true" } else { "false" };
                m.insert("default".into(), json!(d));
            }
            "choice" => {
                if !default_raw.is_empty() && !options.contains(&default_raw) {
                    return Err(format!("触发参数「{key}」的默认值「{default_raw}」不在选项中"));
                }
                m.insert("default".into(), json!(default_raw));
            }
            "number" => {
                if !default_raw.trim().is_empty() && default_raw.trim().parse::<f64>().is_err() {
                    return Err(format!("触发参数「{key}」的默认值必须是数字"));
                }
                m.insert("default".into(), json!(default_raw));
            }
            _ => { m.insert("default".into(), json!(default_raw)); }
        }
        if o.get("required").and_then(|v| v.as_bool()).unwrap_or(false) {
            // 必填且无默认值（choice 未填默认 / text 等）是允许的：运行时由用户填写
            m.insert("required".into(), json!(true));
        }
        if let Some(s) = o.get("placeholder").and_then(|v| v.as_str()).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            m.insert("placeholder".into(), json!(s));
        }
        if let Some(s) = o.get("help").and_then(|v| v.as_str()).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            m.insert("help".into(), json!(s));
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

fn inputs_to_yaml_entries(inputs: &[Value]) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    for inp in inputs {
        let Some(o) = inp.as_object() else { continue };
        let key = o.get("key").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if key.is_empty() { continue; }
        let ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("text");
        let mut d = Map::new();
        if let Some(l) = o.get("label").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            d.insert("description".into(), json!(l));
        }
        let ytype = match ty {
            "textarea" => "textarea",
            "number" => "number",
            "boolean" => "boolean",
            "choice" => "choice",
            _ => "string",
        };
        d.insert("type".into(), json!(ytype));
        let default = o.get("default");
        match ty {
            "choice" => {
                if let Some(opts) = o.get("options").cloned() { d.insert("options".into(), opts); }
                if o.get("widget").and_then(|v| v.as_str()) == Some("radio") { d.insert("ui".into(), json!("radio")); }
                if let Some(dv) = default.and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { d.insert("default".into(), json!(dv)); }
            }
            "boolean" => {
                let b = default.and_then(|v| v.as_str()).map(|s| s == "true").unwrap_or(false);
                d.insert("default".into(), json!(b));
            }
            "number" => {
                if let Some(ds) = default.and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                    match ds.trim().parse::<f64>() {
                        Ok(n) if n.fract() == 0.0 && n.abs() < 9e15 => { d.insert("default".into(), json!(n as i64)); }
                        Ok(n) => { d.insert("default".into(), json!(n)); }
                        Err(_) => { d.insert("default".into(), json!(ds)); }
                    }
                }
            }
            _ => {
                if let Some(ds) = default.and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { d.insert("default".into(), json!(ds)); }
            }
        }
        if o.get("required").and_then(|v| v.as_bool()).unwrap_or(false) { d.insert("required".into(), json!(true)); }
        if let Some(s) = o.get("placeholder").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { d.insert("placeholder".into(), json!(s)); }
        if let Some(s) = o.get("help").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) { d.insert("help".into(), json!(s)); }
        out.push((key, Value::Object(d)));
    }
    out
}

/// 生成 `on.workflow_dispatch.inputs` 的 serde_yaml 结构（保留输入声明顺序；serde_json Map 默认按 key 排序）
fn dispatch_inputs_yaml(inputs: &[Value]) -> Option<serde_yaml::Value> {
    let entries = inputs_to_yaml_entries(inputs);
    if entries.is_empty() { return None; }
    let mut inputs_map = serde_yaml::Mapping::new();
    for (k, v) in entries {
        let yv = serde_yaml::to_value(&v).ok()?;
        inputs_map.insert(serde_yaml::Value::String(k), yv);
    }
    let mut wd = serde_yaml::Mapping::new();
    wd.insert(serde_yaml::Value::String("inputs".into()), serde_yaml::Value::Mapping(inputs_map));
    let mut on = serde_yaml::Mapping::new();
    on.insert(serde_yaml::Value::String("workflow_dispatch".into()), serde_yaml::Value::Mapping(wd));
    Some(serde_yaml::Value::Mapping(on))
}

/// 序列化顶层文档并在末尾插入保序的 `on` 块（当 inputs 非空）
fn to_yaml_doc(doc: &Map<String, Value>, inputs: &[Value]) -> Result<String, String> {
    let mut yv = serde_yaml::to_value(Value::Object(doc.clone())).map_err(|e| e.to_string())?;
    if let Some(on) = dispatch_inputs_yaml(inputs) {
        if let Some(m) = yv.as_mapping_mut() {
            m.insert(serde_yaml::Value::String("on".into()), on);
        }
    }
    serde_yaml::to_string(&yv).map_err(|e| format!("YAML 序列化失败: {e}"))
}

fn sy_str(m: &serde_yaml::Mapping, key: &str) -> Option<String> {
    m.get(serde_yaml::Value::String(key.into())).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn sy_scalar_string(v: &serde_yaml::Value) -> String {
    match v {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// 从工作流 YAML 的 `on.workflow_dispatch.inputs` 解析手动触发参数（兼容 GitHub Actions 语法）
pub fn yaml_dispatch_inputs(yaml: &str) -> Vec<Value> {
    let Ok(yv) = serde_yaml::from_str::<serde_yaml::Value>(yaml) else { return Vec::new() };
    let Some(top) = yv.as_mapping() else { return Vec::new() };
    // 部分 YAML 解析器会把裸 `on` 当作布尔 true；两种都兼容
    let on = top.get(serde_yaml::Value::String("on".into()))
        .or_else(|| top.get(serde_yaml::Value::Bool(true)));
    let Some(wd) = on.and_then(|v| v.as_mapping())
        .and_then(|m| m.get(serde_yaml::Value::String("workflow_dispatch".into())))
        .and_then(|v| v.as_mapping()) else { return Vec::new() };
    let Some(ins) = wd.get(serde_yaml::Value::String("inputs".into())).and_then(|v| v.as_mapping()) else { return Vec::new() };
    let mut raw: Vec<Value> = Vec::new();
    for (k, dv) in ins {
        let Some(key) = k.as_str() else { continue };
        let Some(d) = dv.as_mapping() else { continue };
        let mut it = Map::new();
        it.insert("key".into(), json!(key));
        let label = sy_str(d, "description").or_else(|| sy_str(d, "label")).unwrap_or_default();
        it.insert("label".into(), json!(label));
        let ty = sy_str(d, "type").unwrap_or_else(|| "string".into());
        it.insert("type".into(), json!(ty));
        if let Some(w) = sy_str(d, "ui").or_else(|| sy_str(d, "widget")) { it.insert("widget".into(), json!(w)); }
        if let Some(opts) = d.get(serde_yaml::Value::String("options".into())) {
            if let Some(seq) = opts.as_sequence() {
                let arr: Vec<String> = seq.iter().map(sy_scalar_string).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                it.insert("options".into(), json!(arr));
            } else if let Some(s) = opts.as_str() {
                it.insert("options".into(), json!(s));
            }
        }
        if let Some(dv) = d.get(serde_yaml::Value::String("default".into())) {
            it.insert("default".into(), json!(sy_scalar_string(dv)));
        }
        if let Some(r) = d.get(serde_yaml::Value::String("required".into())).and_then(|v| v.as_bool()) {
            it.insert("required".into(), json!(r));
        }
        if let Some(p) = sy_str(d, "placeholder") { it.insert("placeholder".into(), json!(p)); }
        if let Some(h) = sy_str(d, "help") { it.insert("help".into(), json!(h)); }
        raw.push(Value::Object(it));
    }
    validate_inputs(&Value::Array(raw)).unwrap_or_default()
}

/// 非交互触发（Webhook / Cron）补全手动触发参数默认值，不因必填无默认值而中断
pub fn fill_dispatch_defaults(inputs: &[Value], params: &Value) -> Value {
    let mut out: Map<String, Value> = match params {
        Value::Object(m) => m.iter().map(|(k, v)| {
            let sv = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => scalar_to_string(other),
            };
            (k.clone(), Value::String(sv))
        }).collect(),
        _ => Map::new(),
    };
    for inp in inputs {
        let Some(o) = inp.as_object() else { continue };
        let key = o.get("key").and_then(|v| v.as_str()).unwrap_or("").trim();
        if key.is_empty() || out.contains_key(key) { continue; }
        let ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("text");
        let def = o.get("default").map(scalar_to_string).unwrap_or_default();
        if ty == "boolean" {
            let v = if matches!(def.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on") { "true" } else { "false" };
            out.insert(key.to_string(), Value::String(v.to_string()));
        } else if !def.is_empty() {
            out.insert(key.to_string(), Value::String(def));
        }
    }
    Value::Object(out)
}

/// 运行前校验/补全手动触发参数：填默认值、校验必填/选项/数字/布尔；未声明的额外参数原样保留。
/// 返回值统一为字符串键值对象（与现有 params → env 链路一致）。
pub fn validate_dispatch_params(inputs: &[Value], params: &Value) -> Result<Value, String> {
    let mut out: Map<String, Value> = match params {
        Value::Null => Map::new(),
        Value::Object(m) => m.iter().map(|(k, v)| {
            let sv = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => scalar_to_string(other),
            };
            (k.clone(), Value::String(sv))
        }).collect(),
        _ => return Err("params 必须是对象".into()),
    };
    for inp in inputs {
        let Some(o) = inp.as_object() else { continue };
        let key = o.get("key").and_then(|v| v.as_str()).unwrap_or("").trim();
        if key.is_empty() { continue; }
        let label = o.get("label").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).unwrap_or(key);
        let ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("text");
        let required = o.get("required").and_then(|v| v.as_bool()).unwrap_or(false);
        let default = o.get("default").and_then(|v| v.as_str()).unwrap_or("");
        let cur = out.get(key).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let mut val = if cur.is_empty() {
            if !default.is_empty() { default.to_string() }
            else if required { return Err(format!("触发参数「{label}」为必填项")); }
            else { String::new() }
        } else { cur };
        match ty {
            "choice" => {
                if !val.is_empty() {
                    let ok = o.get("options").and_then(|v| v.as_array())
                        .map(|a| a.iter().any(|x| x.as_str() == Some(val.as_str()))).unwrap_or(false);
                    if !ok {
                        let opts = o.get("options").and_then(|v| v.as_array())
                            .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" / ")).unwrap_or_default();
                        return Err(format!("触发参数「{label}」的值「{val}」不在可选项中（{opts}）"));
                    }
                }
            }
            "number" => {
                if !val.is_empty() && val.parse::<f64>().is_err() {
                    return Err(format!("触发参数「{label}」必须是数字"));
                }
            }
            "boolean" => {
                let lv = val.to_lowercase();
                if !lv.is_empty() && lv != "true" && lv != "false" {
                    return Err(format!("触发参数「{label}」必须是 true 或 false"));
                }
                val = lv;
            }
            _ => {}
        }
        if val.is_empty() { out.remove(key); } else { out.insert(key.to_string(), Value::String(val)); }
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_style_yaml_parses_jobs_uses_with_and_parallel_group() {
        let yaml = r#"
name: demo
env:
  APP_VERSION: 1.2.0
jobs:
  ci:
    runs-on: local
    steps:
      - name: 并行检查A
        run: echo A
        group: p1
      - name: 并行检查B
        run: echo B
        group: p1
      - name: 打包
        run: mvn -B package
      - name: 健康检查
        uses: health-check
        with:
          url: http://127.0.0.1:8080/health
"#;
        let spec = yaml_to_spec(yaml).unwrap();
        let steps = spec["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[0]["group"], "p1");
        assert_eq!(steps[1]["group"], "p1");
        assert_eq!(steps[2]["cmd"], "mvn -B package");
        assert_eq!(steps[3]["kind"], "health_check");
        assert_eq!(steps[3]["base_url"], "http://127.0.0.1:8080/health");

        let back = spec_to_yaml(&spec).unwrap();
        let spec2 = yaml_to_spec(&back).unwrap();
        assert_eq!(spec["steps"], spec2["steps"], "YAML roundtrip must preserve steps");
    }

    #[test]
    fn approval_approvers_roundtrip() {
        let yaml = "name: a\njobs:\n  w:\n    steps:\n      - name: gate\n        uses: approval\n        with:\n          approvers: [alice, role:member]\n";
        let spec = yaml_to_spec(yaml).unwrap();
        assert_eq!(spec["steps"][0]["approvers"], json!(["alice", "role:member"]));
        let back = spec_to_yaml(&spec).unwrap();
        let spec2 = yaml_to_spec(&back).unwrap();
        assert_eq!(spec["steps"], spec2["steps"]);
    }

    #[test]
    fn upload_step_yaml_roundtrip() {
        let y = "name: release\njobs:\n  deploy:\n    steps:\n      - name: 上传产物\n        uses: kunai/upload\n        with:\n          server_id: srv1\n          local: '*.tar.gz'\n          remote_dir: /var/www\n";
        let spec = yaml_to_spec(y).unwrap();
        let st = &spec["steps"][0];
        assert_eq!(st["kind"], "upload");
        assert_eq!(st["server_id"], "srv1");
        assert_eq!(st["local"], "*.tar.gz");
        assert_eq!(st["remote_dir"], "/var/www");
        let back = spec_to_yaml(&spec).unwrap();
        assert_eq!(yaml_to_spec(&back).unwrap()["steps"][0]["server_id"], "srv1");
    }

    #[test]
    fn github_jobs_matrix_and_target_server_parse() {
        let y = r#"name: KunSpring 三端编译
toolchain: { jdk: "21", maven: "3.9" }
artifacts: [kun-spring.tar.gz]
jobs:
  build:
    name: "编译 · ${{ matrix.os }}"
    strategy:
      matrix:
        os: [linux, windows, macos]
        include:
          - os: linux
            target: ssh
            server: ubantu
    steps:
      - name: 编译
        run: ./scripts/build.sh ${{ matrix.os }}
      - name: 单测
        uses: kunai/approval
  lint:
    steps:
      - name: lint
        run: echo lint
"#;
        let jobs = yaml_to_workflow_jobs(y).unwrap();
        assert_eq!(jobs.len(), 4);
        assert_eq!(jobs[0].job_key, "build");
        assert_eq!(jobs[0].key, "build[linux]");
        assert_eq!(jobs[0].name, "编译 · linux");
        assert_eq!(jobs[0].target, "ssh");
        assert_eq!(jobs[0].server, "ubantu");
        assert_eq!(jobs[0].steps[0]["cmd"], "./scripts/build.sh linux");
        assert_eq!(jobs[0].steps[1]["kind"], "approval");
        assert_eq!(jobs[0].toolchain["jdk"], "21");
        assert_eq!(jobs[2].key, "build[macos]");
        assert_eq!(jobs[2].name, "编译 · macos");
        assert_eq!(jobs[3].key, "lint");
        assert_eq!(jobs[3].name, "lint");
    }

    #[test]
    fn job_needs_expand_to_matrix_instance_keys() {
        let y = r#"jobs:
  prepare:
    steps:
      - { name: pre, run: echo pre }
  build:
    needs: [prepare]
    strategy:
      matrix:
        os: [linux, macos]
    steps:
      - name: b
        run: "echo ${{ matrix.os }}"
  approve:
    needs: [build]
    steps:
      - { name: ok, uses: kunai/approval }
"#;
        let jobs = yaml_to_workflow_jobs(y).unwrap();
        let find = |k: &str| jobs.iter().find(|j| j.key == k).unwrap();
        assert!(find("prepare").needs.is_empty());
        assert_eq!(find("build[linux]").needs, vec!["prepare".to_string()]);
        assert_eq!(find("build[linux]").steps[0]["cmd"], "echo linux");
        let approve_needs = &find("approve").needs;
        assert_eq!(approve_needs.len(), 2);
        assert!(approve_needs.contains(&"build[linux]".to_string()) && approve_needs.contains(&"build[macos]".to_string()));
    }

    #[test]
    fn unknown_uses_is_rejected() {
        let err = yaml_to_spec("steps:\n  - name: x\n    uses: docker/login-action@v3\n").unwrap_err();
        assert!(err.contains("暂不支持的 uses"));
    }

    #[test]
    fn editor_saved_jobs_json_parses_checkout() {
        // FlowEditor 保存的 jobs_json 只有 key/target/target_server，没有 job_key/server
        let raw = r#"[{"key":"prepare","name":"前置准备","target":"local","target_server":"","needs":[],"checkout":false,"checkout_mode":"node","steps":[{"id":"n0","name":"前置环境检查","kind":"shell","cmd":"echo ok","next":[]}],"toolchain":{},"env":{},"artifacts":[]}]"#;
        let jobs: Vec<WorkflowJob> = serde_json::from_str(raw).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].key, "prepare");
        assert_eq!(jobs[0].checkout, Some(false));
        assert_eq!(jobs[0].checkout_mode.as_deref(), Some("node"));
        assert_eq!(jobs[0].server, "");
    }

    #[test]
    fn job_checkout_mode_yaml_roundtrip() {
        let y = "name: cm\ncheckout_mode: server\njobs:\n  build_a:\n    checkout_mode: node\n    steps:\n      - { name: a, run: echo a }\n  build_b:\n    checkout-mode: agent\n    steps:\n      - { name: b, run: echo b }\n  build_c:\n    steps:\n      - { name: c, run: echo c }\n";
        let jobs = yaml_to_workflow_jobs(y).unwrap();
        let get = |k: &str| jobs.iter().find(|j| j.key == k).unwrap();
        assert_eq!(get("build_a").checkout_mode.as_deref(), Some("node"));
        assert_eq!(get("build_b").checkout_mode.as_deref(), Some("node"));
        assert_eq!(get("build_c").checkout_mode.as_deref(), Some("server"));
        let jobs_val = serde_json::to_value(&jobs).unwrap();
        let back = jobs_to_yaml("cm", jobs_val.as_array().unwrap(), &[]).unwrap();
        assert!(back.contains("checkout_mode: node"));
        assert!(back.contains("checkout_mode: server"));
        let again = yaml_to_workflow_jobs(&back).unwrap();
        assert_eq!(again.iter().find(|j| j.key == "build_a").unwrap().checkout_mode.as_deref(), Some("node"));
        assert_eq!(again.iter().find(|j| j.key == "build_c").unwrap().checkout_mode.as_deref(), Some("server"));
    }

    #[test]
    fn job_checkout_yaml_roundtrip() {
        let y = "name: c\njobs:\n  prepare:\n    checkout: false\n    steps:\n      - { name: p, run: echo ok }\n  build:\n    checkout: true\n    steps:\n      - { name: b, run: make }\n";
        let jobs = yaml_to_workflow_jobs(y).unwrap();
        let get = |k: &str| jobs.iter().find(|j| j.key == k).unwrap();
        assert_eq!(get("prepare").checkout, Some(false));
        assert_eq!(get("build").checkout, Some(true));
        let jobs_val = serde_json::to_value(&jobs).unwrap();
        let back = jobs_to_yaml("c", jobs_val.as_array().unwrap(), &[]).unwrap();
        assert!(back.contains("checkout: false"));
        assert!(back.contains("checkout: true"));
        let again = yaml_to_workflow_jobs(&back).unwrap();
        assert_eq!(again.iter().find(|j| j.key == "prepare").unwrap().checkout, Some(false));
        assert_eq!(again.iter().find(|j| j.key == "build").unwrap().checkout, Some(true));
    }

    #[test]
    fn dispatch_inputs_validate_and_roundtrip_yaml() {
        let raw = json!([
            { "key": "ENV", "label": "部署环境", "type": "choice", "widget": "radio", "options": ["test", "prod"], "default": "test", "required": true, "help": "选择目标环境" },
            { "key": "DRY_RUN", "label": "演练", "type": "boolean", "default": true },
            { "key": "PORT", "label": "端口", "type": "number", "default": "8080" },
            { "key": "NOTE", "type": "textarea", "placeholder": "备注" }
        ]);
        let inputs = validate_inputs(&raw).unwrap();
        assert_eq!(inputs.len(), 4);
        assert_eq!(inputs[0]["widget"], "radio");
        assert_eq!(inputs[1]["default"], "true");
        assert_eq!(inputs[3]["label"], "NOTE");

        let jobs = vec![json!({ "key": "build", "name": "构建", "steps": [{ "name": "s", "kind": "shell", "cmd": "echo ${{ inputs.ENV }}" }] })];
        let yaml = jobs_to_yaml("wf", &jobs, &inputs).unwrap();
        assert!(yaml.contains("workflow_dispatch:"));
        assert!(yaml.contains("ENV:"));
        let back = yaml_dispatch_inputs(&yaml);
        assert_eq!(back.len(), 4);
        let env_in = back.iter().find(|i| i["key"] == "ENV").unwrap();
        assert_eq!(env_in["options"], json!(["test", "prod"]));
        assert_eq!(env_in["widget"], "radio");
        assert_eq!(env_in["required"], json!(true));
        let dry = back.iter().find(|i| i["key"] == "DRY_RUN").unwrap();
        assert_eq!(dry["type"], "boolean");
        assert_eq!(dry["default"], "true");
        let port = back.iter().find(|i| i["key"] == "PORT").unwrap();
        assert_eq!(port["default"], "8080");
    }

    #[test]
    fn dispatch_inputs_validation_errors() {
        assert!(validate_inputs(&json!([{ "key": "branch", "type": "text" }])).is_err());
        assert!(validate_inputs(&json!([{ "key": "1bad", "type": "text" }])).is_err());
        assert!(validate_inputs(&json!([{ "key": "A", "type": "text" }, { "key": "A", "type": "text" }])).is_err());
        assert!(validate_inputs(&json!([{ "key": "A", "type": "choice" }])).is_err());
        assert!(validate_inputs(&json!([{ "key": "A", "type": "choice", "options": ["x"], "default": "y" }])).is_err());
    }

    #[test]
    fn dispatch_params_fill_defaults_and_validate() {
        let inputs = validate_inputs(&json!([
            { "key": "ENV", "label": "环境", "type": "choice", "options": ["test", "prod"], "default": "test", "required": true },
            { "key": "TAG", "label": "标签", "type": "text", "required": true },
            { "key": "DRY", "label": "演练", "type": "boolean", "default": false }
        ])).unwrap();
        // 未填 TAG → 必填报错
        let err = validate_dispatch_params(&inputs, &json!({})).unwrap_err();
        assert!(err.contains("标签"));
        // 默认值 + 额外参数保留
        let out = validate_dispatch_params(&inputs, &json!({ "TAG": "v1", "EXTRA": "x" })).unwrap();
        assert_eq!(out["ENV"], "test");
        assert_eq!(out["TAG"], "v1");
        assert_eq!(out["DRY"], "false");
        assert_eq!(out["EXTRA"], "x");
        // 非法选项
        let err = validate_dispatch_params(&inputs, &json!({ "TAG": "v1", "ENV": "dev" })).unwrap_err();
        assert!(err.contains("可选项"));
        // 数字校验
        let num_inputs = validate_inputs(&json!([{ "key": "PORT", "type": "number" }])).unwrap();
        assert!(validate_dispatch_params(&num_inputs, &json!({ "PORT": "abc" })).is_err());
        assert!(validate_dispatch_params(&num_inputs, &json!({ "PORT": "8080" })).is_ok());
    }

    #[test]
    fn agent_runs_on_shell_and_plugin_params_roundtrip() {
        let y = r#"
name: win-ci
jobs:
  build:
    runs-on: [self-hosted, windows]
    steps:
      - name: 编译
        shell: powershell
        run: echo hi
      - name: 发布站点
        uses: remote-action
        with:
          action_id: iis:deploy
          site_name: demo
          graceful: true
"#;
        let jobs = yaml_to_workflow_jobs(y).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].target, "agent");
        assert_eq!(jobs[0].server, "label:windows");
        assert_eq!(jobs[0].steps[0]["shell"], "powershell");
        assert_eq!(jobs[0].steps[1]["action_id"], "iis:deploy");
        assert_eq!(jobs[0].steps[1]["plugin_params"]["site_name"], "demo");
        assert_eq!(jobs[0].steps[1]["plugin_params"]["graceful"], json!(true));

        let spec = json!({
            "name": "win-ci",
            "target": "agent",
            "steps": jobs[0].steps
        });
        let back = spec_to_yaml(&spec).unwrap();
        assert!(back.contains("shell: powershell"));
        assert!(back.contains("site_name: demo"));
        assert!(back.contains("runs-on: agent"));
    }
}
