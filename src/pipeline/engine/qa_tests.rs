use super::*;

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

pub(super) async fn load_project_cases(state: &Arc<AppState>, tenant_id: &str, project_id: &str) -> sqlx::Result<Vec<sqlx::postgres::PgRow>> {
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

pub(super) async fn run_api_cases(ctx: &BCtx, ids: &[String], base_url: &str) -> Result<i32, String> {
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

pub(super) async fn run_playwright_test(ctx: &BCtx, step: &Step) -> Result<i32, String> {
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

pub(super) async fn collect_artifacts(state: &Arc<AppState>, tenant_id: &str, build_id: &str, workdir: &str, patterns: &[String]) {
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

