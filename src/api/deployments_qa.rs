use super::*;

// ─────────────── 测试用例 / AI 生成 / 测试执行 ───────────────

pub(super) async fn list_test_cases(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let pid = q.get("project_id").cloned().unwrap_or_default();
    let rows = if pid.is_empty() {
        sqlx::query("SELECT * FROM test_case WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 500").bind(&auth.tenant_id).fetch_all(&s.db).await?
    } else {
        sqlx::query("SELECT * FROM test_case WHERE tenant_id = $1 AND project_id = $2 ORDER BY created_at DESC LIMIT 500").bind(&auth.tenant_id).bind(&pid).fetch_all(&s.db).await?
    };
    let list: Vec<Value> = rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "project_id": db::col_str(r, "project_id"), "suite": db::col_str(r, "suite_name"),
        "name": db::col_str(r, "name"), "kind": db::col_str(r, "kind"), "method": db::col_str(r, "method"),
        "path": db::col_str(r, "path"), "headers": serde_json::from_str::<Value>(&db::col_str(r, "headers_json")).unwrap_or(json!({})),
        "body": db::col_opt(r, "body"), "expected_status": db::col_i64(r, "expected_status"), "expected": format!("{} {}", db::col_i64(r, "expected_status"), db::col_opt(r, "expected_contains").unwrap_or_default()),
        "script": db::col_opt(r, "script"), "ai_generated": db::col_i64(r, "ai_generated") != 0, "created_at": db::col_str(r, "created_at")
    })).collect();
    Ok(Json(Value::Array(list)))
}

#[derive(Deserialize)]
pub(super) struct TestCaseReq {
    project_id: String, suite_name: Option<String>, name: String, kind: Option<String>,
    method: Option<String>, path: String, headers: Option<Value>, body: Option<String>,
    expected_status: Option<i64>, expected_contains: Option<String>, script: Option<String>,
}

pub(super) async fn create_test_case(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<TestCaseReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &req.project_id).await?;
    let id = db::new_id();
    let kind = req.kind.unwrap_or_else(|| "api".into());
    sqlx::query("INSERT INTO test_case (id, tenant_id, project_id, suite_name, name, kind, method, path, headers_json, body, expected_status, expected_contains, script, ai_generated, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 0, $14)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.project_id).bind(req.suite_name.unwrap_or_else(|| "Manual".into())).bind(&req.name)
        .bind(&kind).bind(req.method.unwrap_or_else(|| "GET".into())).bind(&req.path)
        .bind(req.headers.unwrap_or(json!({})).to_string()).bind(&req.body).bind(req.expected_status.unwrap_or(200))
        .bind(&req.expected_contains).bind(&req.script).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "test_case.create", "test_case", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id })))
}

pub(super) async fn update_test_case(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<TestCaseReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("UPDATE test_case SET name = $1, method = $2, path = $3, headers_json = $4, body = $5, expected_status = $6, expected_contains = $7, script = $8 WHERE id = $9 AND tenant_id = $10")
        .bind(&req.name).bind(req.method.unwrap_or_else(|| "GET".into())).bind(&req.path).bind(req.headers.unwrap_or(json!({})).to_string())
        .bind(&req.body).bind(req.expected_status.unwrap_or(200)).bind(&req.expected_contains).bind(&req.script).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "test_case.update", "test_case", &id, "ok", &req.name).await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn delete_test_case(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("DELETE FROM test_case WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct AiGenReq { project_id: String, openapi: String, workdir: Option<String> }
pub(super) async fn ai_generate_cases(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<AiGenReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &req.project_id).await?;
    let wd = req.workdir.unwrap_or_else(|| s.cfg.data_dir.display().to_string());
    let ids = engine::generate_cases_standalone(&s, &auth.tenant_id, &req.project_id, &req.openapi, &wd, None).await.map_err(AppError::bad)?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "ai.generate_cases", "project", &req.project_id, "ok", &format!("{} cases", ids.len())).await;
    Ok(Json(json!({ "case_ids": ids, "count": ids.len() })))
}

#[derive(Deserialize)]
pub(super) struct TestRunReq { case_ids: Option<Vec<String>>, project_id: Option<String>, base_url: Option<String> }
pub(super) async fn create_test_run(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<TestRunReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let mut ids = req.case_ids.unwrap_or_default();
    if ids.is_empty() {
        let rows = if let Some(pid) = &req.project_id {
            sqlx::query("SELECT id FROM test_case WHERE tenant_id = $1 AND project_id = $2 AND kind = 'api'").bind(&auth.tenant_id).bind(pid).fetch_all(&s.db).await?
        } else {
            sqlx::query("SELECT id FROM test_case WHERE tenant_id = $1 AND kind = 'api'").bind(&auth.tenant_id).fetch_all(&s.db).await?
        };
        ids = rows.iter().map(|r| db::col_str(r, "id")).collect();
    }
    let tenant_id = auth.tenant_id.clone();
    let base_url = req.base_url.unwrap_or_default();
    let state = s.clone();
    let run_id = engine::execute_test_cases(&state, &tenant_id, None, &ids, &base_url, &state.cfg.data_dir.display().to_string(), &BTreeMap::new(), &BTreeMap::new())
        .await.map_err(AppError::bad)?;
    Ok(Json(json!({ "run_id": run_id })))
}

pub(super) async fn list_test_runs(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let runs = sqlx::query("SELECT * FROM test_run WHERE tenant_id = $1 ORDER BY started_at DESC LIMIT 50").bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let mut arr = Vec::new();
    for r in runs {
        let rid = db::col_str(&r, "id");
        let res = sqlx::query("SELECT * FROM test_result WHERE run_id = $1 AND tenant_id = $2 ORDER BY name").bind(&rid).bind(&auth.tenant_id).fetch_all(&s.db).await?;
        let results: Vec<Value> = res.iter().map(|x| json!({
            "id": db::col_str(x, "id"), "case_id": db::col_str(x, "case_id"), "name": db::col_str(x, "name"),
            "kind": db::col_str(x, "kind"), "status": db::col_str(x, "status"), "duration_ms": db::col_i64(x, "duration_ms"),
            "error": db::col_opt(x, "error"), "evidence_path": db::col_opt(x, "evidence_path"), "ai_generated": db::col_i64(x, "ai_generated") != 0
        })).collect();
        arr.push(json!({
            "id": rid, "build_id": db::col_opt(&r, "build_id"), "kind": db::col_str(&r, "kind"), "status": db::col_str(&r, "status"),
            "total": db::col_i64(&r, "total"), "passed": db::col_i64(&r, "passed"), "base_url": db::col_opt(&r, "base_url"),
            "started_at": db::col_str(&r, "started_at"), "results": results
        }));
    }
    Ok(Json(Value::Array(arr)))
}

pub(super) async fn get_test_run(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let all = list_test_runs(State(s), auth).await?.0;
    Ok(Json(all.as_array().and_then(|a| a.iter().find(|x| x.get("id").and_then(|i| i.as_str()) == Some(id.as_str())).cloned()).unwrap_or(json!(null))))
}

// ─────────────── 环境 / 部署 / 审批 / 回滚 ───────────────


pub(super) async fn delete_environment(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("DELETE FROM environment WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "environment.delete", "environment", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn list_environments(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let pid = q.get("project_id").cloned().unwrap_or_default();
    let rows = if pid.is_empty() {
        sqlx::query("SELECT e.*, p.name AS project_name FROM environment e LEFT JOIN project p ON p.id = e.project_id WHERE e.tenant_id = $1").bind(&auth.tenant_id).fetch_all(&s.db).await?
    } else {
        sqlx::query("SELECT e.*, p.name AS project_name FROM environment e LEFT JOIN project p ON p.id = e.project_id WHERE e.tenant_id = $1 AND e.project_id = $2").bind(&auth.tenant_id).bind(&pid).fetch_all(&s.db).await?
    };
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "project_id": db::col_str(r, "project_id"), "project_name": db::col_str(r, "project_name"),
        "name": db::col_str(r, "name"), "env_type": db::col_str(r, "env_type"), "type": db::col_str(r, "env_type"),
        "config": serde_json::from_str::<Value>(&db::col_str(r, "config_json")).unwrap_or(json!({}))
    })).collect())))
}

#[derive(Deserialize)]
pub(super) struct EnvReq { project_id: String, name: String, env_type: Option<String>, config: Option<Value> }
pub(super) async fn create_environment(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<EnvReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    check_project_in_tenant(&s, &auth.tenant_id, &req.project_id).await?;
    let id = db::new_id();
    let et = req.env_type.unwrap_or_else(|| "test".into());
    if !["test", "staging", "prod"].contains(&et.as_str()) { return Err(AppError::bad("env_type 仅支持 test / staging / prod")); }
    sqlx::query("INSERT INTO environment (id, tenant_id, project_id, name, env_type, config_json, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.project_id).bind(&req.name).bind(&et)
        .bind(req.config.unwrap_or(json!({})).to_string()).bind(db::now_ts()).execute(&s.db).await?;
    Ok(Json(json!({ "id": id })))
}

pub(super) async fn update_environment(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<EnvReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("UPDATE environment SET name = $1, env_type = $2, config_json = $3 WHERE id = $4 AND tenant_id = $5")
        .bind(&req.name).bind(req.env_type.unwrap_or_else(|| "test".into())).bind(req.config.unwrap_or(json!({})).to_string())
        .bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn list_deployments(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT d.*, e.name AS env_name, e.env_type, p.name AS project_name FROM deployment d JOIN environment e ON e.id = d.environment_id JOIN project p ON p.id = d.project_id WHERE d.tenant_id = $1 ORDER BY d.created_at DESC LIMIT 100")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| {
        let health_str = db::col_str(r, "health_json");
        let mut hj: Value = serde_json::from_str(&health_str).unwrap_or(json!({}));
        if let Some(o) = hj.as_object_mut() {
            if !o.contains_key("services") {
                o.insert("services".into(), json!([]));
            }
            if !o.contains_key("rootDiskUsedPct") {
                o.insert("rootDiskUsedPct".into(), json!(0));
            }
        }
        json!({
            "id": db::col_str(r, "id"), "build_id": db::col_str(r, "build_id"), "buildId": db::col_str(r, "build_id"),
            "project_id": db::col_str(r, "project_id"), "projectName": db::col_str(r, "project_name"), "project_name": db::col_str(r, "project_name"),
            "environment_id": db::col_str(r, "environment_id"), "environment": db::col_str(r, "env_type"), "env_name": db::col_str(r, "env_name"),
            "strategy": db::col_str(r, "strategy"), "status": db::col_str(r, "status"), "rollback_of": db::col_opt(r, "rollback_of"),
            "rollbackOf": db::col_opt(r, "rollback_of"), "deployed_by": db::col_str(r, "deployed_by"), "deployedBy": db::col_str(r, "deployed_by"),
            "approved_by": db::col_opt(r, "approved_by"), "approved_at": db::col_opt(r, "approved_at"),
            "approval_comment": db::col_str(r, "approval_comment"), "error": db::col_opt(r, "error"),
            "at": db::col_str(r, "created_at"), "created_at": db::col_str(r, "created_at"), "health": hj
        })
    }).collect())))
}

#[derive(Deserialize)]
pub(super) struct DepReq { build_id: String, environment_id: String, strategy: Option<String> }
pub(super) async fn create_deployment(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<DepReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let b = sqlx::query("SELECT status, project_id FROM build WHERE id = $1 AND tenant_id = $2").bind(&req.build_id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("构建不存在"))?;
    if db::col_str(&b, "status") != "succeeded" { return Err(AppError::bad("只能部署状态为 succeeded 的构建")); }
    let env_row = sqlx::query("SELECT project_id FROM environment WHERE id = $1 AND tenant_id = $2").bind(&req.environment_id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("环境不存在"))?;
    if db::col_str(&env_row, "project_id") != db::col_str(&b, "project_id") {
        return Err(AppError::bad("目标环境不属于该构建所属项目"));
    }
    let dep_id = engine::create_and_dispatch_deployment(&s, &auth.tenant_id, &req.build_id, &req.environment_id,
        &req.strategy.unwrap_or_else(|| "rolling".into()), &auth.actor(), &auth.role, None, false).await.map_err(AppError::bad)?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "deployment.create", "deployment", &dep_id, "ok", &format!("build={}", req.build_id)).await;
    Ok(Json(json!({ "id": dep_id })))
}

#[derive(Deserialize)]
pub(super) struct ApproveReq { approve: bool, comment: Option<String> }
pub(super) async fn approve_deployment(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<ApproveReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let row = sqlx::query("SELECT status FROM deployment WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("部署记录不存在"))?;
    if db::col_str(&row, "status") != "awaiting_approval" { return Err(AppError::bad("该部署不在待审批状态")); }
    let comment: String = req.comment.unwrap_or_default().trim().chars().take(500).collect();
    let now = db::now_ts();
    if req.approve {
        sqlx::query("UPDATE deployment SET status = 'queued', approved_by = $1, approved_at = $2, approval_comment = $3 WHERE id = $4")
            .bind(&auth.username).bind(&now).bind(&comment).bind(&id).execute(&s.db).await?;
        engine::spawn_deployment(s.clone(), id.clone());
    } else {
        let err_msg = if comment.is_empty() {
            format!("审批被 {} 拒绝", auth.username)
        } else {
            format!("审批被 {} 拒绝：{}", auth.username, comment)
        };
        sqlx::query("UPDATE deployment SET status = 'canceled', approved_by = $1, approved_at = $2, approval_comment = $3, finished_at = $2, error = $4 WHERE id = $5")
            .bind(&auth.username).bind(&now).bind(&comment).bind(&err_msg).bind(&id).execute(&s.db).await?;
    }
    let detail = if comment.is_empty() {
        format!("approve={}", req.approve)
    } else {
        format!("approve={} comment={}", req.approve, comment)
    };
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "deployment.approve", "deployment", &id, if req.approve { "ok" } else { "denied" }, &detail).await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn rollback_deployment(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let cur = sqlx::query("SELECT environment_id, build_id FROM deployment WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("部署记录不存在"))?;
    let env_id = db::col_str(&cur, "environment_id");
    let prev = sqlx::query("SELECT build_id FROM deployment WHERE environment_id = $1 AND tenant_id = $2 AND status = 'succeeded' AND build_id != $3 ORDER BY created_at DESC LIMIT 1")
        .bind(&env_id).bind(&auth.tenant_id).bind(db::col_str(&cur, "build_id")).fetch_optional(&s.db).await?;
    let Some(prev) = prev else { return Err(AppError::bad("没有可回滚到的历史成功部署")); };
    let prev_build = db::col_str(&prev, "build_id");
    let dep_id = engine::create_and_dispatch_deployment(&s, &auth.tenant_id, &prev_build, &env_id, "rollback", &auth.actor(), &auth.role, Some(&id), false)
        .await.map_err(AppError::bad)?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "deployment.rollback", "deployment", &dep_id, "ok", &format!("rollback_of={id} -> build={prev_build}")).await;
    Ok(Json(json!({ "id": dep_id, "rollback_to_build": prev_build })))
}

