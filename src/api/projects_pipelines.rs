use super::*;

// ─────────────── 项目 / 流水线 ───────────────

pub(super) const PROJ_COLS: &[&str] = &["id", "tenant_id", "name", "repo_url", "local_dir", "default_branch", "created_at", "git_cred_id", "note", "checkout_mode"];

pub(super) async fn list_projects(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT id, tenant_id, name, repo_url, local_dir, default_branch, created_at, git_cred_id, note, checkout_mode FROM project WHERE tenant_id = $1 ORDER BY created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(db::rows_json(&rows, PROJ_COLS)))
}

#[derive(Deserialize)]
pub(super) struct ProjectReq {
    name: String, repo_url: Option<String>, local_dir: Option<String>, default_branch: Option<String>,
    git_token: Option<String>, git_credential_id: Option<String>, note: Option<String>,
    checkout_mode: Option<String>,
}

pub(super) fn parse_project_checkout_mode(raw: Option<&str>) -> Result<Option<&'static str>, AppError> {
    match raw.map(str::trim).map(|s| s.to_ascii_lowercase()).as_deref() {
        None | Some("") => Ok(None),
        Some("server") => Ok(Some("server")),
        Some("node") => Ok(Some("node")),
        Some(_) => Err(AppError::bad("checkout_mode 仅支持 server 或 node")),
    }
}


pub(super) async fn save_git_credential_if_any(s: &Arc<AppState>, tenant_id: &str, project_id: &str, req: &ProjectReq) -> ApiResult<String> {
    if let Some(t) = req.git_token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        if t.len() > 512 { return Err(AppError::bad("令牌过长")); }
        let ct = crypto::seal(&s.key, t).map_err(AppError::internal)?;
        let cid = db::new_id();
        sqlx::query("INSERT INTO credential (id, tenant_id, project_id, name, kind, ciphertext, updated_at) VALUES ($1, $2, $3, $4, 'git_token', $5, $6)")
            .bind(&cid).bind(tenant_id).bind(project_id).bind(format!("git-token-{}", req.name.trim())).bind(ct).bind(db::now_ts())
            .execute(&s.db).await?;
        return Ok(cid);
    }
    if let Some(cid) = req.git_credential_id.as_deref() { return Ok(cid.to_string()); }
    // 编辑时未传 token 则保留原项目的凭据
    let row = sqlx::query("SELECT git_cred_id FROM project WHERE id = $1 AND tenant_id = $2").bind(project_id).bind(tenant_id).fetch_optional(&s.db).await?;
    Ok(row.map(|r| db::col_str(&r, "git_cred_id")).unwrap_or_default())
}

pub(super) async fn create_project(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ProjectReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    if req.name.trim().is_empty() { return Err(AppError::bad("项目名不能为空")); }
    let id = db::new_id();
    let secret = hex::encode(rand::random::<[u8; 16]>());
    let git_cred_id = save_git_credential_if_any(&s, &auth.tenant_id, &id, &req).await?;
    let note = req.note.as_deref().map(str::trim).unwrap_or("");
    let checkout_mode = parse_project_checkout_mode(req.checkout_mode.as_deref())?.unwrap_or("server");
    sqlx::query("INSERT INTO project (id, tenant_id, name, repo_url, local_dir, default_branch, webhook_secret, created_at, git_cred_id, note, checkout_mode) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)")
        .bind(&id).bind(&auth.tenant_id).bind(req.name.trim()).bind(req.repo_url.unwrap_or_default()).bind(req.local_dir.unwrap_or_default())
        .bind(req.default_branch.unwrap_or_else(|| "main".into())).bind(&secret).bind(db::now_ts()).bind(&git_cred_id).bind(note).bind(checkout_mode).execute(&s.db).await?;
    sqlx::query("INSERT INTO environment (id, tenant_id, project_id, name, env_type, config_json, created_at) VALUES ($1, $2, $3, 'test', 'test', '{}', $4)")
        .bind(db::new_id()).bind(&auth.tenant_id).bind(&id).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "project.create", "project", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id, "webhook_secret": secret, "webhook_path": format!("/webhooks/git/{id}") })))
}

pub(super) async fn update_project(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<ProjectReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let git_cred_id = save_git_credential_if_any(&s, &auth.tenant_id, &id, &req).await?;
    let note = req.note.as_deref().map(str::trim);
    let checkout_mode = parse_project_checkout_mode(req.checkout_mode.as_deref())?;
    sqlx::query("UPDATE project SET name = $1, repo_url = $2, local_dir = $3, default_branch = $4, git_cred_id = $5, note = COALESCE($6, note), checkout_mode = COALESCE($7, checkout_mode) WHERE id = $8 AND tenant_id = $9")
        .bind(&req.name).bind(req.repo_url.unwrap_or_default()).bind(req.local_dir.unwrap_or_default())
        .bind(req.default_branch.unwrap_or_else(|| "main".into())).bind(&git_cred_id).bind(note).bind(checkout_mode).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "project.update", "project", &id, "ok", &req.name).await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn delete_project(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let prow = sqlx::query("SELECT name FROM project WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("项目不存在或不属于当前团队"))?;
    let pname = db::col_str(&prow, "name");
    let tid = &auth.tenant_id;
    let stmts = [
        "DELETE FROM approval_gate WHERE build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM artifact WHERE build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM build_log WHERE build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM test_result WHERE run_id IN (SELECT id FROM test_run WHERE tenant_id = $2 AND build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)) OR case_id IN (SELECT id FROM test_case WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM test_run WHERE tenant_id = $2 AND build_id IN (SELECT id FROM build WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM test_case WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM job_run WHERE job_id IN (SELECT id FROM schedule_job WHERE tenant_id = $2 AND pipeline_id IN (SELECT id FROM pipeline WHERE project_id = $1 AND tenant_id = $2))",
        "DELETE FROM schedule_job WHERE tenant_id = $2 AND pipeline_id IN (SELECT id FROM pipeline WHERE project_id = $1 AND tenant_id = $2)",
        "DELETE FROM deployment WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM environment WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM credential WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM build WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM pipeline WHERE project_id = $1 AND tenant_id = $2",
        "DELETE FROM project WHERE id = $1 AND tenant_id = $2",
    ];
    for sql in stmts {
        sqlx::query(sql).bind(&id).bind(tid).execute(&s.db).await.map_err(|e| AppError::internal(format!("清理项目关联数据失败: {e}")))?;
    }
    db::audit(&s.db, tid, &auth.actor(), "project.delete", "project", &id, "ok", &format!("删除项目 {pname} 及全部关联流水线/构建/环境/用例数据")).await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn get_project_webhook(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT webhook_secret FROM project WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("项目不存在"))?;
    Ok(Json(json!({ "webhook_url": format!("/webhooks/git/{id}"), "webhook_secret": db::col_str(&row, "webhook_secret") })))
}

pub(super) const PL_COLS: &[&str] = &["id", "tenant_id", "project_id", "name", "trigger_kind", "target_kind", "target_server", "steps_json", "toolchain_json", "env_json", "artifacts_json", "enabled", "created_at", "repo_workflow_path", "jobs_json", "inputs_json", "concurrency_mode", "concurrency_group", "webhook_branches"];

pub(super) fn decode_pipeline(v: &Value) -> Value {
    let mut o = v.clone();
    if let Some(obj) = o.as_object_mut() {
        for (k, jk) in [("steps_json", "steps"), ("toolchain_json", "toolchain"), ("env_json", "env"), ("artifacts_json", "artifacts"), ("jobs_json", "jobs"), ("inputs_json", "inputs")] {
            let raw = obj.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            let parsed: Value = serde_json::from_str(&raw).unwrap_or(json!(null));
            obj.insert(jk.into(), parsed);
        }
        if let Some(b) = obj.get("enabled").and_then(|x| x.as_i64()) { obj.insert("enabled".into(), json!(b != 0)); }
        let name = obj.get("name").cloned().unwrap_or(Value::Null);
        obj.insert("pipeline_name".into(), name);
    }
    o
}

pub(super) async fn list_pipelines(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT p.*, pr.name AS project_name FROM pipeline p LEFT JOIN project pr ON pr.id = p.project_id WHERE p.tenant_id = $1 ORDER BY p.created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let mut arr: Vec<Value> = rows.iter().map(|r| db::row_json(r, PL_COLS)).collect();
    for (i, r) in rows.iter().enumerate() {
        arr[i]["project_name"] = json!(db::col_str(r, "project_name"));
        arr[i] = decode_pipeline(&arr[i]);
    }
    Ok(Json(Value::Array(arr)))
}

#[derive(Deserialize)]
pub(super) struct PipelineReq {
    name: String, project_id: String,
    trigger: Option<String>, trigger_kind: Option<String>,
    target: Option<String>, target_kind: Option<String>,
    server: Option<String>, target_server: Option<String>,
    steps: Value, toolchain: Option<Value>, env: Option<Value>, artifacts: Option<Value>,
    enabled: Option<bool>, repo_workflow_path: Option<String>, jobs: Option<Value>,
    inputs: Option<Value>, concurrency_mode: Option<String>, concurrency_group: Option<String>,
    webhook_branches: Option<String>,
}

pub(crate) fn normalize_concurrency_mode(raw: Option<&str>) -> Result<String, AppError> {
    match raw.map(str::trim).unwrap_or("allow") {
        "" | "allow" => Ok("allow".to_string()),
        "cancel_previous" => Ok("cancel_previous".to_string()),
        "queue_exclusive" => Ok("queue_exclusive".to_string()),
        other => Err(AppError::bad(format!("不支持的并发模式: {other}（仅支持 allow / cancel_previous / queue_exclusive）"))),
    }
}

pub(crate) fn resolve_concurrency_key(pipeline_id: &str, group_tpl: &str, branch: &str) -> String {
    let tpl = group_tpl.trim();
    if tpl.is_empty() {
        format!("pl:{pipeline_id}:{branch}")
    } else {
        let expanded = tpl
            .replace("${{ branch }}", branch)
            .replace("${{branch}}", branch)
            .replace("${branch}", branch)
            .replace("${inputs.BRANCH}", branch);
        format!("grp:{expanded}")
    }
}

pub(super) fn validate_pipeline(req: &PipelineReq) -> Result<Vec<Step>, AppError> {
    if req.name.trim().is_empty() { return Err(AppError::bad("流水线名称不能为空")); }
    let steps: Vec<Step> = serde_json::from_value(req.steps.clone()).map_err(|e| AppError::bad(format!("steps 格式错误: {e}")))?;
    if steps.is_empty() { return Err(AppError::bad("至少需要一个步骤")); }
    for s in &steps {
        match s.kind.as_str() {
            "shell" | "deploy" => if s.cmd.is_none() && s.action_id.is_none() { return Err(AppError::bad(format!("步骤 {} 缺少 cmd", s.name))); },
            "remote_action" => if s.action_id.is_none() { return Err(AppError::bad(format!("步骤 {} 缺少 action_id", s.name))); },
            "approval" => {}
            _ => {}
        }
    }
    Ok(steps)
}

pub(super) async fn check_project_in_tenant(s: &Arc<AppState>, tenant_id: &str, project_id: &str) -> ApiResult<()> {
    let ok = sqlx::query("SELECT id FROM project WHERE id = $1 AND tenant_id = $2").bind(project_id).bind(tenant_id).fetch_optional(&s.db).await?.is_some();
    if ok { Ok(()) } else { Err(AppError::bad("项目不存在或不属于当前团队")) }
}

pub(super) async fn create_pipeline(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<PipelineReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &req.project_id).await?;
    let steps = validate_pipeline(&req)?;
    if let Err(e) = crate::dag::validate_graph(&steps) { return Err(AppError::bad(e)); }
    let id = db::new_id();
    let trig = req.trigger_kind.clone().or(req.trigger.clone()).unwrap_or_else(|| "manual".into());
    let target = req.target_kind.clone().or(req.target.clone()).unwrap_or_else(|| "local".into());
    if !["local", "remote", "docker", "ssh", "agent"].contains(&target.as_str()) { return Err(AppError::bad("target 仅支持 local / remote / docker / ssh / agent")); }
    let inputs = crate::workflow::validate_inputs(req.inputs.as_ref().unwrap_or(&json!([]))).map_err(AppError::bad)?;
    let conc_mode = normalize_concurrency_mode(req.concurrency_mode.as_deref())?;
    let conc_group = req.concurrency_group.clone().unwrap_or_default().trim().chars().take(128).collect::<String>();
    let wb_branches = req.webhook_branches.clone().unwrap_or_default().trim().chars().take(255).collect::<String>();
    let jobs_json = match &req.jobs {
        Some(Value::Array(a)) if !a.is_empty() => req.jobs.as_ref().unwrap().to_string(),
        _ => String::new(),
    };
    sqlx::query("INSERT INTO pipeline (id, tenant_id, project_id, name, trigger_kind, target_kind, target_server, steps_json, toolchain_json, env_json, artifacts_json, enabled, created_at, repo_workflow_path, jobs_json, inputs_json, concurrency_mode, concurrency_group, webhook_branches) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.project_id).bind(&req.name).bind(&trig).bind(&target)
        .bind(&req.server.or(req.target_server).unwrap_or_default())
        .bind(req.steps.to_string()).bind(req.toolchain.clone().unwrap_or(json!({})).to_string())
        .bind(req.env.clone().unwrap_or(json!({})).to_string()).bind(req.artifacts.clone().unwrap_or(json!([])).to_string())
        .bind(if req.enabled.unwrap_or(true) { 1 } else { 0 }).bind(db::now_ts()).bind(req.repo_workflow_path.clone().unwrap_or_default())
        .bind(&jobs_json)
        .bind(json!(inputs).to_string())
        .bind(&conc_mode)
        .bind(&conc_group)
        .bind(&wb_branches)
        .execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "pipeline.create", "pipeline", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id })))
}

pub(super) async fn update_pipeline(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<PipelineReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let steps = validate_pipeline(&req)?;
    if let Err(e) = crate::dag::validate_graph(&steps) { return Err(AppError::bad(e)); }
    let inputs_norm = match &req.inputs { Some(v) => Some(crate::workflow::validate_inputs(v).map_err(AppError::bad)?), None => None };
    let conc_mode_opt = match &req.concurrency_mode { Some(m) => Some(normalize_concurrency_mode(Some(m))?), None => None };
    let conc_group_opt = req.concurrency_group.as_ref().map(|g| g.trim().chars().take(128).collect::<String>());
    let wb_branches_opt = req.webhook_branches.as_ref().map(|g| g.trim().chars().take(255).collect::<String>());
    let trig = req.trigger_kind.clone().or(req.trigger.clone()).unwrap_or_else(|| "manual".into());
    let target = req.target_kind.clone().or(req.target.clone()).unwrap_or_else(|| "local".into());
    let r = sqlx::query("UPDATE pipeline SET name = $1, trigger_kind = $2, target_kind = $3, target_server = $4, steps_json = $5, toolchain_json = $6, env_json = $7, artifacts_json = $8, enabled = $9, repo_workflow_path = $10 WHERE id = $11 AND tenant_id = $12")
        .bind(&req.name).bind(&trig).bind(&target).bind(&req.server.or(req.target_server).unwrap_or_default())
        .bind(req.steps.to_string()).bind(req.toolchain.clone().unwrap_or(json!({})).to_string())
        .bind(req.env.clone().unwrap_or(json!({})).to_string()).bind(req.artifacts.clone().unwrap_or(json!([])).to_string())
        .bind(if req.enabled.unwrap_or(true) { 1 } else { 0 }).bind(req.repo_workflow_path.clone().unwrap_or_default()).bind(&id).bind(&auth.tenant_id)
        .execute(&s.db).await?;
    if r.rows_affected() == 0 { return Err(AppError::not_found("流水线不存在")); }
    if let Some(cm) = conc_mode_opt {
        sqlx::query("UPDATE pipeline SET concurrency_mode = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(&cm).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    if let Some(cg) = conc_group_opt {
        sqlx::query("UPDATE pipeline SET concurrency_group = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(&cg).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    if let Some(wb) = wb_branches_opt {
        sqlx::query("UPDATE pipeline SET webhook_branches = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(&wb).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    if let Some(jobs) = &req.jobs {
        let jobs_str = match jobs {
            Value::Array(a) if a.is_empty() => String::new(),
            other => other.to_string(),
        };
        sqlx::query("UPDATE pipeline SET jobs_json = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(jobs_str).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    if let Some(inputs) = inputs_norm {
        sqlx::query("UPDATE pipeline SET inputs_json = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(json!(inputs).to_string()).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "pipeline.update", "pipeline", &id, "ok", &req.name).await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn delete_pipeline(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    sqlx::query("DELETE FROM pipeline WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "pipeline.delete", "pipeline", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct RunReq { branch: Option<String>, commit_sha: Option<String>, params: Option<Value> }

pub(crate) async fn load_pipeline_yaml_for_tenant(s: &Arc<AppState>, tenant_id: &str, id: &str) -> ApiResult<Value> {
    let row = sqlx::query("SELECT p.project_id, p.repo_workflow_path, p.jobs_json, p.inputs_json, p.name, p.steps_json, p.toolchain_json, p.env_json, p.artifacts_json, p.target_kind, pr.default_branch FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
        .bind(id).bind(tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("流水线不存在"))?;
    let project_id = db::col_str(&row, "project_id");
    let repo_wf = db::col_str(&row, "repo_workflow_path");
    let branch = db::col_str(&row, "default_branch");
    let inputs = resolve_pipeline_inputs(s, tenant_id, &row, &branch).await;
    if !repo_wf.trim().is_empty() {
        let want = repo_wf.trim().trim_start_matches('/').split('#').next().unwrap_or("").to_string();
        let files = scan_project_workflow_files(s, tenant_id, &project_id, &branch).await?;
        if let Some((_, content)) = files.into_iter().find(|(p, _)| p == &want) {
            return Ok(json!({ "path": want, "content": content, "source": "repo", "project_id": project_id, "name": db::col_str(&row, "name"), "inputs": inputs }));
        }
    }
    // 回退：由当前 jobs_json 生成 YAML
    let mut jobs: Vec<Value> = serde_json::from_str(&db::col_str(&row, "jobs_json")).unwrap_or_default();
    if jobs.is_empty() {
        let steps: Value = serde_json::from_str(&db::col_str(&row, "steps_json")).unwrap_or(json!([]));
        jobs.push(json!({ "name": db::col_str(&row, "name"), "steps": steps, "toolchain": serde_json::from_str::<Value>(&db::col_str(&row, "toolchain_json")).unwrap_or(json!({})), "target": db::col_str(&row, "target_kind") }));
    }
    let stored_inputs: Vec<Value> = serde_json::from_str(&db::col_str(&row, "inputs_json")).unwrap_or_default();
    let yaml = crate::workflow::jobs_to_yaml(&db::col_str(&row, "name"), &jobs, &stored_inputs).map_err(AppError::bad)?;
    Ok(json!({ "path": repo_wf, "content": yaml, "source": "generated", "project_id": project_id, "name": db::col_str(&row, "name"), "inputs": inputs }))
}

pub(super) async fn pipeline_workflow_yaml(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    Ok(Json(load_pipeline_yaml_for_tenant(&s, &auth.tenant_id, &id).await?))
}

/// 解析流水线的手动触发参数定义（画布保存的 inputs_json 优先 → 仓库 YAML 的 on.workflow_dispatch.inputs）
pub(crate) async fn resolve_pipeline_inputs(
    s: &Arc<AppState>, tenant_id: &str, row: &sqlx::postgres::PgRow, branch: &str,
) -> Vec<Value> {
    let stored: Vec<Value> = serde_json::from_str(&db::col_str(row, "inputs_json")).unwrap_or_default();
    if !stored.is_empty() { return stored; }
    let repo_wf = db::col_str(row, "repo_workflow_path");
    if repo_wf.trim().is_empty() { return stored; }
    let project_id = db::col_str(row, "project_id");
    let want = repo_wf.trim().trim_start_matches('/').split('#').next().unwrap_or("").to_string();
    if let Ok(files) = scan_project_workflow_files(s, tenant_id, &project_id, branch).await {
        if let Some((_, content)) = files.into_iter().find(|(p, _)| p == &want) {
            return crate::workflow::yaml_dispatch_inputs(&content);
        }
    }
    stored
}

/// 手动触发弹窗用：返回当前流水线的触发参数定义 + 全局环境变量（只读回显）
pub(super) async fn pipeline_inputs(
    State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT p.*, pr.default_branch FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("流水线不存在"))?;
    let branch = q.get("branch").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        .unwrap_or_else(|| db::col_str(&row, "default_branch"));
    let inputs = resolve_pipeline_inputs(&s, &auth.tenant_id, &row, &branch).await;
    let env: Value = serde_json::from_str(&db::col_str(&row, "env_json")).unwrap_or(json!({}));
    Ok(Json(json!({ "inputs": inputs, "env": env })))
}

/// 解析流水线当前的工作流 job 定义（画布/编辑器保存的 jobs_json 优先 → 仓库 YAML → 画布单个隐式 job）
pub(super) async fn resolve_pipeline_jobs(
    s: &Arc<AppState>, tenant_id: &str, row: &sqlx::postgres::PgRow, branch: &str,
) -> Result<Vec<crate::workflow::WorkflowJob>, AppError> {
    let project_id = db::col_str(row, "project_id");
    let repo_wf = db::col_str(row, "repo_workflow_path");
    let jobs_json = db::col_str(row, "jobs_json");
    let stored_jobs: Vec<crate::workflow::WorkflowJob> = if jobs_json.trim().is_empty() { vec![] } else { serde_json::from_str(&jobs_json).unwrap_or_default() };
    let jobs = if !stored_jobs.is_empty() {
        stored_jobs
    } else if !repo_wf.trim().is_empty() {
        let want = repo_wf.trim().trim_start_matches('/').to_string();
        let files = scan_project_workflow_files(s, tenant_id, &project_id, branch).await?;
        let content = files.into_iter().find(|(p, _)| p == &want).map(|(_, c)| c)
            .ok_or_else(|| AppError::bad(format!("仓库工作流文件不存在：{want}（分支 {branch}）")))?;
        crate::workflow::yaml_to_workflow_jobs(&content).map_err(AppError::bad)?
    } else {
        let steps: Value = serde_json::from_str(&db::col_str(row, "steps_json")).unwrap_or(json!([]));
        vec![crate::workflow::WorkflowJob {
            key: String::new(), job_key: String::new(), name: db::col_str(row, "name"),
            steps: steps.as_array().cloned().unwrap_or_default(),
            toolchain: serde_json::from_str(&db::col_str(row, "toolchain_json")).unwrap_or(json!({})),
            env: serde_json::from_str(&db::col_str(row, "env_json")).unwrap_or(json!({})),
            artifacts: serde_json::from_str(&db::col_str(row, "artifacts_json")).unwrap_or(json!([])),
            target: db::col_str(row, "target_kind"), server: db::col_str(row, "target_server"), needs: Vec::new(),
            checkout: None,
            checkout_mode: None,
        }]
    };
    Ok(jobs)
}

pub async fn trigger_pipeline_run(
    s: &Arc<AppState>,
    tenant_id: &str,
    row: &sqlx::postgres::PgRow,
    branch_opt: Option<&str>,
    commit_sha: &str,
    actor: &str,
    raw_params: &Value,
    strict_inputs: bool,
) -> Result<(String, Vec<String>), AppError> {
    let id = db::col_str(row, "id");
    let project_id = db::col_str(row, "project_id");
    let branch = branch_opt
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| db::col_str(row, "default_branch"));

    // 解析 job 定义：优先用平台保存的 jobs_json（同步/编辑器可改）；没有则读仓库 YAML；画布流水线 → 单个隐式 job
    let jobs = resolve_pipeline_jobs(s, tenant_id, row, &branch).await?;
    if jobs.is_empty() { return Err(AppError::bad("工作流没有定义任何 job")); }
    let trigger_inputs = resolve_pipeline_inputs(s, tenant_id, row, &branch).await;
    let params = if strict_inputs {
        crate::workflow::validate_dispatch_params(&trigger_inputs, raw_params).map_err(AppError::bad)?
    } else {
        crate::workflow::fill_dispatch_defaults(&trigger_inputs, raw_params)
    };

    let run_id = db::new_id();
    let now = db::now_ts();
    let inherited_tk = db::col_str(row, "target_kind");
    let inherited_ts = db::col_str(row, "target_server");
    let conc_mode = normalize_concurrency_mode(Some(&db::col_str(row, "concurrency_mode"))).unwrap_or_else(|_| "allow".into());
    let conc_group = db::col_str(row, "concurrency_group");
    let conc_key = resolve_concurrency_key(&id, &conc_group, &branch);

    if conc_mode == "cancel_previous" {
        let prior_runs = sqlx::query(
            "SELECT id FROM workflow_run
             WHERE tenant_id = $1 AND status IN ('queued','running','waiting_approval')
               AND (concurrency_key = $2 OR (concurrency_key = '' AND pipeline_id = $3 AND branch = $4))",
        )
        .bind(tenant_id).bind(&conc_key).bind(&id).bind(&branch)
        .fetch_all(&s.db).await.unwrap_or_default();
        for pr in prior_runs {
            let old_rid = db::col_str(&pr, "id");
            let brows = sqlx::query("SELECT id, status FROM build WHERE run_id = $1 AND tenant_id = $2")
                .bind(&old_rid).bind(tenant_id).fetch_all(&s.db).await.unwrap_or_default();
            let cancel_map = s.cancel.lock().await;
            for br in &brows {
                let bid = db::col_str(br, "id");
                let st = db::col_str(br, "status");
                if matches!(st.as_str(), "queued" | "waiting_approval") {
                    sqlx::query("UPDATE build SET status = 'canceled', finished_at = $1 WHERE id = $2 AND status IN ('queued','waiting_approval')")
                        .bind(&now).bind(&bid).execute(&s.db).await.ok();
                    sqlx::query("UPDATE approval_gate SET status = 'canceled', decided_at = $1, comment = CASE WHEN comment = '' THEN '运行已取消' ELSE comment END WHERE build_id = $2 AND status = 'pending'")
                        .bind(&now).bind(&bid).execute(&s.db).await.ok();
                }
                if let Some(flag) = cancel_map.get(&bid) {
                    flag.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            drop(cancel_map);
            sqlx::query("UPDATE workflow_run SET status = 'canceled', finished_at = $1 WHERE id = $2 AND tenant_id = $3 AND status IN ('queued','running','waiting_approval')")
                .bind(&now).bind(&old_rid).bind(tenant_id).execute(&s.db).await.ok();
            s.run_sources.cleanup(&old_rid, &s.cfg.data_dir).await;
            db::audit(&s.db, tenant_id, actor, "run.concurrency_cancel", "workflow_run", &old_rid, "ok", &format!("superseded by {run_id} (key={conc_key})")).await;
        }
    }

    let initial_status = if conc_mode == "queue_exclusive" { "queued" } else { "running" };
    sqlx::query("INSERT INTO workflow_run (id, tenant_id, pipeline_id, project_id, branch, trigger_by, params_json, status, job_count, created_at, started_at, pipeline_name_snap, project_name_snap, concurrency_key, concurrency_mode) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)")
        .bind(&run_id).bind(tenant_id).bind(&id).bind(&project_id).bind(&branch).bind(actor)
        .bind(params.to_string()).bind(initial_status).bind(jobs.len() as i64).bind(&now).bind(&now)
        .bind(db::col_str(row, "name")).bind(db::col_str(row, "project_name"))
        .bind(&conc_key).bind(&conc_mode).execute(&s.db).await?;

    let mut build_ids: Vec<String> = Vec::new();
    for job in &jobs {
        let mut tk = if job.target.trim().is_empty() { inherited_tk.clone() } else { job.target.trim().to_lowercase() };
        if tk.is_empty() { tk = "local".into(); }
        let ts = if tk == "agent" {
            let sel = if !job.server.trim().is_empty() { job.server.trim().to_string() } else { inherited_ts.clone() };
            if sel.is_empty() { return Err(AppError::bad(format!("job「{}」target 为 agent 但未指定探针或标签", job.name))); }
            sel
        } else if !job.server.trim().is_empty() {
            let srow = sqlx::query("SELECT id FROM server WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
                .bind(tenant_id).bind(job.server.trim()).fetch_optional(&s.db).await?;
            db::col_str(&srow.ok_or_else(|| AppError::bad(format!("服务器「{}」不存在", job.server)))?, "id")
        } else if tk == "ssh" { inherited_ts.clone() } else { String::new() };
        if !["local", "docker", "ssh", "agent", "remote"].contains(&tk.as_str()) { return Err(AppError::bad(format!("不支持的 target: {tk}"))); }
        if tk == "ssh" && ts.is_empty() { return Err(AppError::bad(format!("job「{}」target 为 ssh 但未指定 server", job.name))); }
        let bid = engine::create_job_build(s, tenant_id, &id, &project_id, &branch, commit_sha, actor, &params, &run_id, job, &tk, &ts).await?;
        build_ids.push(bid);
    }
    engine::spawn_run_scheduler(s.clone(), run_id.clone());
    Ok((run_id, build_ids))
}

pub(super) async fn run_pipeline(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, body: Option<Json<RunReq>>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT p.*, pr.default_branch, pr.name AS project_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("流水线不存在"))?;
    let req = body.map(|j| j.0).unwrap_or(RunReq { branch: None, commit_sha: None, params: None });
    let commit_sha = req.commit_sha.unwrap_or_default();
    let raw_params = req.params.unwrap_or(json!({}));
    let (run_id, build_ids) = trigger_pipeline_run(
        &s, &auth.tenant_id, &row, req.branch.as_deref(), &commit_sha, &auth.actor(), &raw_params, true,
    ).await?;
    Ok(Json(json!({ "run_id": run_id, "build_id": build_ids.first().cloned().unwrap_or_default(), "build_ids": build_ids })))
}


pub(super) fn ls_remote_branch_names(txt: &str) -> Vec<String> {
    let mut branches: Vec<String> = txt.lines().filter_map(|l| l.split_once("refs/heads/").map(|(_, b)| b.trim().to_string()))
        .filter(|b| !b.is_empty()).collect();
    branches.sort(); branches.dedup();
    branches
}

pub(super) fn branch_items_from_names(names: &[String], source: &str) -> Vec<Value> {
    names.iter().map(|n| json!({ "name": n, "source": source })).collect()
}

/// 本地仓库分支：refs/heads/* 标记为本机，refs/remotes/origin/* 标记为 origin 远端
pub(super) fn local_repo_branch_items(txt: &str) -> Vec<Value> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in txt.lines() {
        let rn = line.trim();
        let (name, source) = if let Some(n) = rn.strip_prefix("refs/heads/") {
            (n, "local")
        } else if let Some(n) = rn.strip_prefix("refs/remotes/origin/") {
            if n == "HEAD" { continue; }
            (n, "remote")
        } else { continue; };
        if name.is_empty() || !seen.insert(format!("{source}:{name}")) { continue; }
        items.push(json!({ "name": name, "source": source }));
    }
    items
}

pub(super) async fn project_branches(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT repo_url, local_dir, default_branch, git_cred_id FROM project WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("项目不存在"))?;
    let repo = db::col_str(&row, "repo_url");
    let local = db::col_str(&row, "local_dir");
    let has_repo = !repo.is_empty();
    let url = if has_repo { repo.clone() } else { local.clone() };
    let default_branch = db::col_str(&row, "default_branch");
    if url.is_empty() {
        return Ok(Json(json!({ "branches": [default_branch], "branch_items": [{ "name": default_branch, "source": "default" }], "default_branch": default_branch })));
    }
    if url.starts_with('-') || url.len() > 512 { return Err(AppError::bad("非法仓库地址")); }
    // 本地目录项目：直接读本地仓库的 refs/heads 与 refs/remotes/origin，区分「本机」与「origin/」分支
    if !has_repo && !local.is_empty() {
        let local_out = tokio::time::timeout(std::time::Duration::from_secs(10),
            tokio::process::Command::new("git").args(["-C", &local, "for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes/origin"]).stdin(std::process::Stdio::null()).output()).await;
        if let Ok(Ok(o)) = local_out {
            if o.status.success() {
                let items = local_repo_branch_items(&String::from_utf8_lossy(&o.stdout));
                if !items.is_empty() {
                    let mut branches: Vec<String> = items.iter().filter_map(|x| x["name"].as_str().map(String::from)).collect();
                    branches.sort(); branches.dedup();
                    return Ok(Json(json!({ "branches": branches, "branch_items": items, "default_branch": default_branch })));
                }
            }
        }
    }
    let state_arc = s.clone();
    let cred_id = db::col_str(&row, "git_cred_id");
    let mut askpass = None;
    let mut envs = crate::git_auth::plain_git_env();
    if let Some(tok) = crate::git_auth::decrypt_cred(&state_arc, &auth.tenant_id, &cred_id).await {
        if let Ok(ap) = crate::git_auth::make_askpass(&tok) { envs = ap.env.clone(); askpass = Some(ap); }
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(15),
        tokio::process::Command::new("git").args(["ls-remote", "--heads", "--", &url]).envs(&envs).stdin(std::process::Stdio::null()).output()).await;
    drop(askpass);
    match out {
        Ok(Ok(o)) if o.status.success() => {
            let txt = String::from_utf8_lossy(&o.stdout);
            let mut branches = ls_remote_branch_names(&txt);
            if branches.is_empty() { branches.push(default_branch.clone()); }
            let source = if has_repo { "remote" } else { "local" };
            let items = branch_items_from_names(&branches, source);
            Ok(Json(json!({ "branches": branches, "branch_items": items, "default_branch": default_branch })))
        }
        Ok(Ok(o)) => Ok(Json(json!({ "branches": [default_branch.clone()], "branch_items": [{ "name": default_branch, "source": "default" }], "default_branch": default_branch, "warning": crate::git_auth::friendly_git_error(&String::from_utf8_lossy(&o.stderr)) }))),
        _ => Ok(Json(json!({ "branches": [default_branch.clone()], "branch_items": [{ "name": default_branch, "source": "default" }], "default_branch": default_branch, "warning": "拉取远端分支超时，可手动输入分支名" })))
    }
}


#[derive(Deserialize)]
pub(super) struct GitBranchesReq { repo_url: String, token: Option<String> }
pub(super) async fn git_remote_branches(State(s): State<Arc<AppState>>, _auth: Auth, Json(req): Json<GitBranchesReq>) -> ApiResult<Json<Value>> {
    let _ = &s;
    let url = req.repo_url.trim().to_string();
    if url.is_empty() || url.starts_with('-') || url.len() > 512 { return Err(AppError::bad("请填写合法的仓库地址")); }
    let mut askpass = None;
    let mut envs = crate::git_auth::plain_git_env();
    if let Some(t) = req.token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        if t.len() > 512 { return Err(AppError::bad("令牌过长")); }
        let ap = crate::git_auth::make_askpass(t).map_err(AppError::bad)?;
        envs = ap.env.clone();
        askpass = Some(ap);
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(15),
        tokio::process::Command::new("git").args(["ls-remote", "--heads", "--", &url]).envs(&envs).stdin(std::process::Stdio::null()).output()).await;
    drop(askpass);
    match out {
        Ok(Ok(o)) if o.status.success() => {
            let txt = String::from_utf8_lossy(&o.stdout);
            let branches = ls_remote_branch_names(&txt);
            let items = branch_items_from_names(&branches, "remote");
            Ok(Json(json!({ "branches": branches, "branch_items": items, "count": branches.len() })))
        }
        Ok(Ok(o)) => Err(AppError::bad(crate::git_auth::friendly_git_error(&String::from_utf8_lossy(&o.stderr)))),
        _ => Err(AppError::bad("拉取远端分支超时（15 秒），请确认服务器能访问该仓库")),
    }
}


// ─────────────── Git Webhook（多平台 HMAC / Token 校验 + 分支/Tag 过滤） ───────────────

pub fn wildcard_match(pat: &str, text: &str) -> bool {
    if !pat.contains('*') {
        return pat == text;
    }
    let parts: Vec<&str> = pat.split('*').collect();
    let mut rest = text;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            if !rest.starts_with(part) {
                return false;
            }
            rest = &rest[part.len()..];
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else if let Some(pos) = rest.find(part) {
            rest = &rest[pos + part.len()..];
        } else {
            return false;
        }
    }
    true
}

pub fn webhook_ref_matches(filter: &str, git_ref: &str, clean_name: &str) -> bool {
    let tokens: Vec<&str> = filter
        .split(|c: char| matches!(c, ',' | '，' | ';' | '；') || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return true;
    }
    let is_tag = git_ref.starts_with("refs/tags/");
    let mut has_positive = false;
    let mut matched_positive = false;
    for raw in tokens {
        let (neg, pat) = if let Some(rest) = raw.strip_prefix('!') {
            (true, rest.trim())
        } else {
            (false, raw)
        };
        if pat.is_empty() {
            continue;
        }
        let hit = if let Some(tp) = pat.strip_prefix("tag:").or_else(|| pat.strip_prefix("tags:")) {
            is_tag && wildcard_match(tp.trim(), clean_name)
        } else if let Some(tp) = pat.strip_prefix("refs/tags/") {
            is_tag && wildcard_match(tp, clean_name)
        } else if let Some(bp) = pat.strip_prefix("refs/heads/") {
            !is_tag && wildcard_match(bp, clean_name)
        } else {
            !is_tag && wildcard_match(pat, clean_name)
        };
        if neg {
            if hit {
                return false;
            }
        } else {
            has_positive = true;
            if hit {
                matched_positive = true;
            }
        }
    }
    if has_positive { matched_positive } else { true }
}

pub fn verify_webhook_signature(secret: &str, headers: &HeaderMap, body: &[u8]) -> bool {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    use hmac::{Hmac, Mac};
    use sha2::Sha256;

    if let Some(sig) = headers.get("x-hub-signature-256").and_then(|v| v.to_str().ok()) {
        if crypto::verify_github_signature(secret, body, Some(sig)) {
            return true;
        }
    }
    if let Some(gl_token) = headers.get("x-gitlab-token").and_then(|v| v.to_str().ok()) {
        if crypto::ct_eq(gl_token, secret) {
            return true;
        }
    }
    if let Some(ge_token) = headers.get("x-gitee-token").and_then(|v| v.to_str().ok()) {
        if crypto::ct_eq(ge_token, secret) {
            return true;
        }
        if let Some(ts) = headers.get("x-gitee-timestamp").and_then(|v| v.to_str().ok()) {
            let payload = format!("{ts}\n{secret}");
            if let Ok(mut mac) = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()) {
                mac.update(payload.as_bytes());
                let expected = B64.encode(mac.finalize().into_bytes());
                if crypto::ct_eq(ge_token, &expected) {
                    return true;
                }
            }
        }
    }
    if let Some(gitea_sig) = headers.get("x-gitea-signature").and_then(|v| v.to_str().ok()) {
        let expected = crypto::hmac_sha256_hex(secret.as_bytes(), body);
        let candidate = gitea_sig.trim().strip_prefix("sha256=").unwrap_or(gitea_sig.trim());
        if crypto::ct_eq(candidate, &expected) {
            return true;
        }
    }
    false
}

pub(super) async fn webhook_git(State(s): State<Arc<AppState>>, Path(project_id): Path<String>, headers: HeaderMap, body: Bytes) -> ApiResult<Json<Value>> {
    let prow = sqlx::query("SELECT tenant_id, webhook_secret, default_branch FROM project WHERE id = $1").bind(&project_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("project not found"))?;
    let secret = db::col_str(&prow, "webhook_secret");
    let tenant_id = db::col_str(&prow, "tenant_id");
    if !verify_webhook_signature(&secret, &headers, &body) {
        db::audit(&s.db, &tenant_id, &format!("webhook:{project_id}"), "webhook.trigger", "project", &project_id, "denied", "invalid signature").await;
        return Err(AppError::unauthorized("Webhook 签名校验失败"));
    }
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let sha = v.get("after").and_then(|c| c.as_str())
        .or_else(|| v.get("head_commit").and_then(|h| h.get("id")).and_then(|c| c.as_str())).unwrap_or("").to_string();
    if v.get("deleted").and_then(Value::as_bool) == Some(true)
        || sha == "0000000000000000000000000000000000000000"
    {
        return Ok(Json(json!({ "triggered": 0, "skipped": "ref_deleted" })));
    }
    let git_ref = v.get("ref").and_then(Value::as_str).unwrap_or("").to_string();
    let branch = if let Some(b) = git_ref.strip_prefix("refs/heads/") {
        b.to_string()
    } else if let Some(t) = git_ref.strip_prefix("refs/tags/") {
        t.to_string()
    } else if !git_ref.is_empty() {
        git_ref.clone()
    } else {
        db::col_str(&prow, "default_branch")
    };
    let actor = format!("webhook:{project_id}");
    let rows = sqlx::query("SELECT p.*, pr.default_branch, pr.name AS project_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.project_id = $1 AND p.tenant_id = $2 AND p.enabled = 1 AND p.trigger_kind IN ('webhook', 'both')")
        .bind(&project_id).bind(&tenant_id).fetch_all(&s.db).await?;
    let mut run_ids = Vec::new();
    let mut ids = Vec::new();
    let mut skipped_filter = 0usize;
    for r in &rows {
        let filter = db::col_str(r, "webhook_branches");
        if !webhook_ref_matches(&filter, &git_ref, &branch) {
            skipped_filter += 1;
            continue;
        }
        match trigger_pipeline_run(&s, &tenant_id, r, Some(&branch), &sha, &actor, &json!({}), false).await {
            Ok((rid, bids)) => {
                run_ids.push(rid);
                ids.extend(bids);
            }
            Err(e) => {
                tracing::warn!("webhook trigger pipeline failed: {}", e.msg);
            }
        }
    }
    Ok(Json(json!({ "triggered": run_ids.len(), "skipped_filter": skipped_filter, "run_ids": run_ids, "build_ids": ids })))
}


// ─────────────── DAG Dry Run 预检 / 审批节点 / 仓库工作流文件 ───────────────

#[derive(Default, Deserialize)]
pub(crate) struct DryRunReq {
    pub jobs: Option<Value>,
    pub steps: Option<Value>,
    pub yaml: Option<String>,
    pub target: Option<String>,
    pub toolchain: Option<Value>,
}

pub(super) fn norm_agent_tc_ver(tool: &str, v: &str, raw: &str) -> String {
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
}

pub(super) async fn workflow_dry_run(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<DryRunReq>) -> ApiResult<Json<Value>> {
    Ok(Json(evaluate_dry_run(&s, &auth.tenant_id, req).await?))
}

pub(crate) async fn evaluate_dry_run(s: &Arc<AppState>, tenant_id: &str, req: DryRunReq) -> ApiResult<Value> {
    let jobs: Vec<crate::workflow::WorkflowJob> = if let Some(Value::Array(arr)) = req.jobs.as_ref().filter(|v| v.as_array().map(|a| !a.is_empty()).unwrap_or(false)) {
        serde_json::from_value(Value::Array(arr.clone())).map_err(|e| AppError::bad(format!("jobs 格式错误: {e}")))?
    } else if let Some(y) = req.yaml.as_deref().filter(|s| !s.trim().is_empty()) {
        crate::workflow::yaml_to_workflow_jobs(y).map_err(AppError::bad)?
    } else {
        let steps_arr = req.steps.and_then(|v| v.as_array().cloned()).unwrap_or_default();
        vec![crate::workflow::WorkflowJob {
            key: "main".into(),
            job_key: "main".into(),
            name: "主执行分支".into(),
            steps: steps_arr,
            toolchain: req.toolchain.unwrap_or(json!({})),
            env: json!({}),
            artifacts: json!([]),
            target: req.target.unwrap_or_else(|| "local".into()),
            server: String::new(),
            needs: Vec::new(),
            checkout: None,
            checkout_mode: None,
        }]
    };

    let multi = jobs.len() > 1;
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut levels: Vec<Vec<String>> = Vec::new();
    let mut job_stages: Vec<Vec<String>> = Vec::new();
    let mut toolchain_report: Vec<Value> = Vec::new();
    let mut total_steps = 0usize;

    // Job 级 needs 校验与分层
    let job_keys: std::collections::HashSet<&str> = jobs.iter().map(|j| j.key.as_str()).filter(|k| !k.is_empty()).collect();
    if multi {
        let mut by_key_idx: HashMap<&str, usize> = HashMap::new();
        for (i, j) in jobs.iter().enumerate() {
            if !j.key.is_empty() { by_key_idx.insert(j.key.as_str(), i); }
        }
        for j in &jobs {
            for n in &j.needs {
                if !job_keys.contains(n.as_str()) {
                    errors.push(format!("分支「{}」依赖的上游分支「{n}」不存在", j.name));
                }
            }
        }
        let mut indeg = vec![0usize; jobs.len()];
        let mut adj = vec![Vec::<usize>::new(); jobs.len()];
        for (i, j) in jobs.iter().enumerate() {
            for n in &j.needs {
                if let Some(&u) = by_key_idx.get(n.as_str()) {
                    if u != i { adj[u].push(i); indeg[i] += 1; }
                }
            }
        }
        let mut cur: Vec<usize> = (0..jobs.len()).filter(|&i| indeg[i] == 0).collect();
        let mut visited = 0usize;
        while !cur.is_empty() {
            job_stages.push(cur.iter().map(|&i| jobs[i].name.clone()).collect());
            let mut next = Vec::new();
            for u in cur {
                visited += 1;
                for &v in &adj[u] {
                    indeg[v] -= 1;
                    if indeg[v] == 0 { next.push(v); }
                }
            }
            cur = next;
        }
        if visited < jobs.len() {
            errors.push("检测到分支 needs 依赖闭环，请检查分支依赖关系".into());
        }
    }

    for (jidx, job) in jobs.iter().enumerate() {
        let pfx = if multi { format!("分支「{}」：", job.name) } else { String::new() };
        let steps: Vec<Step> = match serde_json::from_value(Value::Array(job.steps.clone())) {
            Ok(v) => v,
            Err(e) => { errors.push(format!("{pfx}步骤格式错误: {e}")); continue; }
        };
        total_steps += steps.len();
        let graph = match crate::dag::validate_graph(&steps) {
            Ok(g) => Some(g),
            Err(e) => { errors.push(format!("{pfx}{e}")); None }
        };
        for (i, st) in steps.iter().enumerate() {
            if let Some(expr) = st.if_expr.as_deref().filter(|s| !s.trim().is_empty()) {
                if let Err(e) = crate::dag::validate_condition(expr) {
                    errors.push(format!("{pfx}步骤 {}({}) 条件语法错误: {}", i + 1, st.name, e));
                }
            }
            match st.kind.as_str() {
                "shell" | "deploy" => {
                    if st.cmd.as_deref().unwrap_or("").trim().is_empty() {
                        errors.push(format!("{pfx}步骤「{}」缺少 run 命令", st.name));
                    }
                }
                "remote_action" => {
                    if st.action_id.as_deref().unwrap_or("").trim().is_empty() {
                        errors.push(format!("{pfx}步骤「{}」缺少 action_id", st.name));
                    }
                }
                "upload" => {
                    if let Some(sid) = st.server_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                        let srow = sqlx::query("SELECT protocol FROM server WHERE id = $1 AND tenant_id = $2")
                            .bind(sid).bind(tenant_id).fetch_optional(&s.db).await?;
                        match srow {
                            None => errors.push(format!("{pfx}步骤「{}」的目标服务器不存在", st.name)),
                            Some(sr) => {
                                let proto = db::col_str(&sr, "protocol");
                                if !matches!(proto.as_str(), "ssh" | "sftp" | "ftp") {
                                    errors.push(format!("{pfx}步骤「{}」的目标服务器协议 {proto} 不支持上传", st.name));
                                }
                            }
                        }
                    } else {
                        errors.push(format!("{pfx}步骤「{}」缺少目标服务器 server_id", st.name));
                    }
                }
                _ => {}
            }
            if st.kind == "shell" && st.cmd.as_deref().unwrap_or("").contains("deploy") {
                warnings.push(format!("{pfx}步骤「{}」包含部署动作，失败会中断后续依赖它的节点", st.name));
            }
        }
        if jidx == 0 {
            if let Some(g) = graph {
                let mut lv_of: Vec<usize> = vec![0; steps.len()];
                for &i in &g.topo_order {
                    lv_of[i] = g.preds[i].iter().map(|&p| lv_of[p] + 1).max().unwrap_or(0);
                }
                let max_lv = lv_of.iter().max().copied().unwrap_or(0);
                for lv in 0..=max_lv {
                    levels.push(steps.iter().enumerate().filter(|(i, _)| lv_of[*i] == lv).map(|(_, s)| s.name.clone()).collect());
                }
                let roots: Vec<&str> = (0..steps.len()).filter(|i| g.preds[*i].is_empty()).map(|i| steps[i].name.as_str()).collect();
                if roots.len() > 1 {
                    warnings.push(format!("{pfx}存在 {} 个并行入口节点（无上游连线）：{}，它们会同时启动执行", roots.len(), roots.join("、 ")));
                }
            }
        }

        let tk = if job.target.trim().is_empty() { "local" } else { job.target.trim() };
        match tk {
            "local" => {
                if !cfg!(windows) {
                    for st in &steps {
                        if st.shell.as_deref().map(|v| v.eq_ignore_ascii_case("cmd")).unwrap_or(false) {
                            warnings.push(format!("{pfx}步骤「{}」指定了 CMD，但当前主服务端并非 Windows", st.name));
                        }
                    }
                }
                let rep = engine::dry_run_toolchain(s, tenant_id, &job.toolchain).await;
                for mut t in rep {
                    if !t["ok"].as_bool().unwrap_or(false) {
                        errors.push(format!(
                            "{pfx}本机工具链不匹配：{} 要求 {}，实际 {}",
                            t["tool"].as_str().unwrap_or(""),
                            t["want"].as_str().unwrap_or(""),
                            t["got"].as_str().unwrap_or("未安装")
                        ));
                    }
                    if multi { t["job"] = json!(job.name); }
                    toolchain_report.push(t);
                }
            }
            "agent" => {
                match s.agents.inspect_agent_selector(&s.db, tenant_id, &job.server).await {
                    Err(e) => errors.push(format!("{pfx}{e}")),
                    Ok(matched) => {
                        let has_shell = steps.iter().any(|st| matches!(st.kind.as_str(), "shell" | "deploy"));
                        if has_shell && matched.iter().all(|(a, _)| a.security_mode == kunai_agent_proto::SecurityMode::PluginOnly) {
                            errors.push(format!("{pfx}匹配探针均处于 plugin_only 安全模式，禁止执行 Shell/部署脚本"));
                        }
                        if matched.iter().all(|(a, _)| !a.os.eq_ignore_ascii_case("windows")) {
                            for st in &steps {
                                if st.shell.as_deref().map(|v| v.eq_ignore_ascii_case("cmd")).unwrap_or(false) {
                                    warnings.push(format!("{pfx}步骤「{}」指定了 CMD，但匹配探针非 Windows 节点", st.name));
                                }
                            }
                        }
                        if let Some(tc_obj) = job.toolchain.as_object() {
                            for (k, v) in tc_obj {
                                let Some(want) = v.as_str().map(str::trim).filter(|x| !x.is_empty() && *x != "system") else { continue };
                                let tool = if k == "jdk" { "java" } else { k.as_str() };
                                let mut found_info: Option<(String, String, String)> = None;
                                for (ag, tcs) in &matched {
                                    if let Some(hit) = tcs.iter().find(|t| {
                                        if t.version == "?" { return false; }
                                        let tn = if t.tool == "jdk" { "java" } else { t.tool.as_str() };
                                        if tn != tool { return false; }
                                        let nv = norm_agent_tc_ver(tool, &t.version, &t.raw);
                                        crate::toolchain::version_matches(tool, want, &nv)
                                            || crate::toolchain::version_matches(tool, want, &t.version)
                                    }) {
                                        found_info = Some((ag.name.clone(), hit.version.clone(), hit.path.clone()));
                                        break;
                                    }
                                }
                                let ag_label = matched.iter().map(|(a, _)| a.name.as_str()).collect::<Vec<_>>().join("/");
                                match found_info {
                                    Some((ag_name, ver, path)) => {
                                        toolchain_report.push(json!({
                                            "job": job.name, "target": format!("agent:{ag_name}"),
                                            "tool": k, "want": want, "got": ver, "raw": path, "ok": true
                                        }));
                                    }
                                    None => {
                                        errors.push(format!("{pfx}探针「{ag_label}」未找到匹配的 {k} {want}"));
                                        toolchain_report.push(json!({
                                            "job": job.name, "target": format!("agent:{ag_label}"),
                                            "tool": k, "want": want, "got": "未安装", "raw": "", "ok": false
                                        }));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "ssh" => {
                let sid = job.server.trim();
                if sid.is_empty() {
                    errors.push(format!("{pfx}执行位置为 SSH，但未指定目标服务器"));
                } else {
                    let srow = sqlx::query("SELECT name, protocol FROM server WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
                        .bind(tenant_id).bind(sid).fetch_optional(&s.db).await?;
                    match srow {
                        None => errors.push(format!("{pfx}SSH 服务器「{sid}」不存在")),
                        Some(sr) => {
                            let proto = db::col_str(&sr, "protocol");
                            if proto != "ssh" && proto != "sftp" {
                                errors.push(format!("{pfx}服务器「{}」协议 {proto} 不支持 SSH 执行", db::col_str(&sr, "name")));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Ok(json!({
        "ok": errors.is_empty(),
        "errors": errors,
        "warnings": warnings,
        "levels": levels,
        "job_stages": job_stages,
        "toolchain_report": toolchain_report,
        "steps_count": total_steps,
        "jobs_count": jobs.len()
    }))
}

/// 审批权限：管理员始终可审批；节点指定了 approvers（用户名 或 role:<角色>）时，名单内非 viewer 成员也可审批

pub(super) async fn scan_project_workflow_files(s: &Arc<AppState>, tenant_id: &str, id: &str, branch: &str) -> Result<Vec<(String, String)>, AppError> {
    let row = sqlx::query("SELECT repo_url, local_dir, git_cred_id FROM project WHERE id = $1 AND tenant_id = $2").bind(id).bind(tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("项目不存在"))?;
    let repo_url = db::col_str(&row, "repo_url");
    let local_dir = db::col_str(&row, "local_dir");
    let tmp = s.cfg.data_dir.join("tmp-repo-scan").join(db::new_id());
    let scan_root: std::path::PathBuf = if !repo_url.is_empty() {
        std::fs::create_dir_all(&tmp).ok();
        let mut ap_env = crate::git_auth::plain_git_env();
        let mut ap_guard = None;
        if let Some(tok) = crate::git_auth::decrypt_cred(s, tenant_id, &db::col_str(&row, "git_cred_id")).await {
            if let Ok(ap) = crate::git_auth::make_askpass(&tok) { ap_env = ap.env.clone(); ap_guard = Some(ap); }
        }
        let out = tokio::time::timeout(std::time::Duration::from_secs(40),
            tokio::process::Command::new("git").args(["clone", "--depth", "1", "--branch", branch, "--", &repo_url]).arg(&tmp).envs(&ap_env).stdin(std::process::Stdio::null()).output()).await;
        drop(ap_guard);
        match out {
            Ok(Ok(o)) if o.status.success() => tmp.clone(),
            Ok(Ok(o)) => { let _ = std::fs::remove_dir_all(&tmp); return Err(AppError::bad(format!("git clone 拉取失败: {}", String::from_utf8_lossy(&o.stderr).chars().take(300).collect::<String>()))); }
            _ => { let _ = std::fs::remove_dir_all(&tmp); return Err(AppError::bad("git clone 超时或失败")); }
        }
    } else if !local_dir.is_empty() { std::path::PathBuf::from(&local_dir) } else {
        return Err(AppError::bad("项目未配置 Git 仓库地址或本地目录"));
    };

    let mut files = Vec::new();
    let root_str = scan_root.display().to_string().trim_end_matches('/').to_string();
    for sub in [".kunai-flow", ".github/workflows"] {
        if let Ok(rd) = std::fs::read_dir(format!("{root_str}/{sub}")) {
            for e in rd.flatten().take(20) {
                let p = e.path();
                let ext_ok = p.extension().map(|x| x == "yml" || x == "yaml").unwrap_or(false);
                if p.is_file() && ext_ok {
                    let rel = format!("{sub}/{}", e.file_name().to_string_lossy());
                    if let Ok(content) = std::fs::read_to_string(&p) {
                        if content.len() <= 256 * 1024 { files.push((rel, content)); }
                    }
                }
            }
        }
    }
    if !repo_url.is_empty() { let _ = std::fs::remove_dir_all(&tmp); }
    Ok(files)
}

pub(super) async fn repo_workflows(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT default_branch FROM project WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("项目不存在"))?;
    let branch = q.get("branch").cloned().filter(|b| !b.is_empty()).unwrap_or_else(|| db::col_str(&row, "default_branch"));
    let files = scan_project_workflow_files(&s, &auth.tenant_id, &id, &branch).await?
        .into_iter().map(|(path, content)| json!({ "path": path, "content": content })).collect::<Vec<_>>();
    Ok(Json(json!({ "files": files, "count": files.len() })))
}

#[derive(Deserialize)]
pub(super) struct SyncWorkflowsReq { branch: Option<String> }

pub(super) async fn sync_project_workflows(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<SyncWorkflowsReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &id).await?;
    let row = sqlx::query("SELECT default_branch FROM project WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("项目不存在"))?;
    let branch = req.branch.clone().filter(|b| !b.is_empty()).unwrap_or_else(|| db::col_str(&row, "default_branch"));
    let files = scan_project_workflow_files(&s, &auth.tenant_id, &id, &branch).await?;
    let mut created = Vec::new();
    let mut skipped = Vec::new();
    for (path, content) in files {
        let jobs = match crate::workflow::yaml_to_workflow_jobs(&content) {
            Ok(v) => v,
            Err(e) => { tracing::warn!("忽略仓库工作流 {path}: {e}"); skipped.push(json!({ "path": path, "reason": e })); continue; }
        };
        if jobs.is_empty() { continue; }
        let jobs_meta = serde_json::to_value(&jobs).unwrap_or(json!([]));
        let exists = sqlx::query("SELECT id FROM pipeline WHERE project_id = $1 AND repo_workflow_path = $2 AND tenant_id = $3")
            .bind(&id).bind(&path).bind(&auth.tenant_id).fetch_optional(&s.db).await?;
        if let Some(er) = exists {
            // 已存在时只刷新 job 列表（仓库 YAML 改了 matrix/job 名）
            let pid = db::col_str(&er, "id");
            sqlx::query("UPDATE pipeline SET jobs_json = $1 WHERE id = $2").bind(jobs_meta.to_string()).bind(&pid).execute(&s.db).await?;
            continue;
        }
        let name = crate::workflow::yaml_workflow_name(&content)
            .or_else(|| jobs.first().map(|j| j.name.clone())).filter(|s| !s.is_empty()).unwrap_or_else(|| path.clone());
        // 流水线行上的字段用于展示/兜底，实际每次触发按仓库 YAML 的 jobs 执行
        let first = &jobs[0];
        let mut tk = first.target.trim().to_lowercase();
        let mut ts = String::new();
        if !first.server.trim().is_empty() {
            if let Some(sr) = sqlx::query("SELECT id FROM server WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
                .bind(&auth.tenant_id).bind(first.server.trim()).fetch_optional(&s.db).await? { ts = db::col_str(&sr, "id"); }
            if tk.is_empty() { tk = "ssh".into(); }
        }
        if !["local", "docker", "ssh"].contains(&tk.as_str()) || tk.is_empty() { tk = "local".into(); ts.clear(); }
        if tk == "ssh" && ts.is_empty() { tk = "local".into(); }
        let pid = db::new_id();
        sqlx::query("INSERT INTO pipeline (id, tenant_id, project_id, name, trigger_kind, target_kind, target_server, steps_json, toolchain_json, env_json, artifacts_json, enabled, created_at, repo_workflow_path, jobs_json) VALUES ($1,$2,$3,$4,'manual',$5,$6,$7,$8,$9,$10,1,$11,$12,$13)")
            .bind(&pid).bind(&auth.tenant_id).bind(&id).bind(&name)
            .bind(&tk).bind(&ts)
            .bind(Value::Array(first.steps.clone()).to_string())
            .bind(first.toolchain.to_string())
            .bind(first.env.to_string())
            .bind(first.artifacts.to_string())
            .bind(db::now_ts()).bind(&path).bind(jobs_meta.to_string()).execute(&s.db).await?;
        db::audit(&s.db, &auth.tenant_id, &auth.actor(), "pipeline.sync", "pipeline", &pid, "ok", &path).await;
        created.push(json!({ "id": pid, "name": name, "path": path, "job_count": jobs.len() }));
    }
    Ok(Json(json!({ "count": created.len(), "created": created, "skipped": skipped })))
}

