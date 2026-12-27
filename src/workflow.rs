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
            }
            "remote_action" => {
                let aid = o.get("action_id").and_then(as_str).or_else(|| wstr("action_id"))
                    .ok_or_else(|| format!("第 {} 个 remote-action 缺少 action_id", idx + 1))?;
                step.insert("action_id".into(), Value::String(aid));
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
    Ok(Value::Object(out))
}

/// 内部工作流规格转 GitHub Actions 风格 YAML
pub fn spec_to_yaml(spec: &Value) -> Result<String, String> {
    let name = spec.get("name").and_then(|v| v.as_str()).unwrap_or("kunai-flow workflow");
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
                "shell" => { y.insert("run".into(), json!(s.get("cmd").and_then(|v| v.as_str()).unwrap_or(""))); }
                "deploy" => { y.insert("uses".into(), json!("deploy")); with.insert("cmd".into(), json!(s.get("cmd").and_then(|v| v.as_str()).unwrap_or(""))); }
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
    serde_yaml::to_string(&Value::Object(doc)).map_err(|e| format!("YAML 序列化失败: {e}"))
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
    fn unknown_uses_is_rejected() {
        let err = yaml_to_spec("steps:\n  - name: x\n    uses: docker/login-action@v3\n").unwrap_err();
        assert!(err.contains("暂不支持的 uses"));
    }
}
