use super::*;

// ─────────────── 构建 / 日志 SSE / 重跑 / 制品 ───────────────

/// 按 needs 依赖算 job 所在层（0=入口，无依赖；上游缺失按 0 处理；有环保护）
pub(super) fn run_job_layer(jobs: &[Value], key: &str, memo: &mut std::collections::HashMap<String, i64>, visiting: &mut Vec<String>) -> i64 {
    if let Some(v) = memo.get(key) { return *v; }
    if visiting.iter().any(|k| k == key) { return 0; }
    let needs: Vec<String> = jobs.iter().find(|j| j.get("job_key").and_then(|v| v.as_str()) == Some(key))
        .and_then(|j| j.get("needs"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    visiting.push(key.to_string());
    let mut max = -1i64;
    for n in &needs {
        if jobs.iter().any(|j| j.get("job_key").and_then(|v| v.as_str()) == Some(n.as_str())) {
            max = max.max(run_job_layer(jobs, n, memo, visiting));
        }
    }
    visiting.pop();
    let layer = if max < 0 { 0 } else { max + 1 };
    memo.insert(key.to_string(), layer);
    layer
}

pub(crate) async fn run_with_jobs(s: &Arc<AppState>, r: &sqlx::postgres::PgRow) -> Value {
    let id = db::col_str(r, "id");
    let jrows = sqlx::query("SELECT b.id, b.job_key, b.job_name, b.status, b.commit_sha, b.started_at, b.finished_at, b.steps_state, b.job_def_json, b.resolved_steps_json, COALESCE(p.steps_json, '') AS steps_json FROM build b LEFT JOIN pipeline p ON p.id = b.pipeline_id WHERE b.run_id = $1 ORDER BY b.started_at, b.job_key")
        .bind(&id).fetch_all(&s.db).await
        .unwrap_or_else(|e| { tracing::warn!("load run jobs failed: {e}"); Vec::new() });
    let mut jobs = Vec::new();
    let mut run_commit_sha = String::new();
    let mut status_list: Vec<&str> = Vec::with_capacity(jrows.len());
    let mut job_statuses: Vec<String> = Vec::with_capacity(jrows.len());
    for jr in &jrows {
        let st = db::col_str(jr, "status");
        let csha = db::col_str(jr, "commit_sha");
        if run_commit_sha.is_empty() && !csha.is_empty() { run_commit_sha = csha.clone(); }
        job_statuses.push(st.clone());
        let steps_state: Value = serde_json::from_str(&db::col_str(jr, "steps_state")).unwrap_or(json!([]));
        // 链路图展开 job 内部步骤用：只带 name/kind，避免把完整步骤定义塞进轮询接口
        let job_def = serde_json::from_str::<Value>(&db::col_str(jr, "job_def_json")).ok();
        let resolved_raw = db::col_str(jr, "resolved_steps_json");
        let meta_full: Value = if !resolved_raw.is_empty() { serde_json::from_str(&resolved_raw).unwrap_or(json!([])) }
            else if let Some(steps) = job_def.as_ref().and_then(|v| v.get("steps").cloned()) { steps }
            else { serde_json::from_str(&db::col_str(jr, "steps_json")).unwrap_or(json!([])) };
        let steps_meta: Vec<Value> = meta_full.as_array().map(|a| a.iter().map(|m| json!({
            "name": m.get("name").cloned().unwrap_or(Value::Null), "kind": m.get("kind").cloned().unwrap_or(Value::Null)
        })).collect()).unwrap_or_default();
        jobs.push(json!({
            "id": db::col_str(jr, "id"), "job_key": db::col_str(jr, "job_key"), "job_name": db::col_str(jr, "job_name"),
            "status": st, "commit_sha": csha, "started_at": db::col_str(jr, "started_at"), "finished_at": db::col_str(jr, "finished_at"),
            "needs": serde_json::from_str::<Value>(&db::col_str(jr, "job_def_json")).ok().and_then(|v| v.get("needs").cloned()).unwrap_or(json!([])),
            "steps_state": steps_state, "steps_meta": steps_meta
        }));
    }
    // 按 needs 拓扑分层排序（入口 → 并行层 → 汇合），同层保持原顺序；与编排预览/画布一致，避免按创建顺序显示错乱
    let mut layers: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for j in &jobs {
        let k = j.get("job_key").and_then(|v| v.as_str()).unwrap_or("");
        let mut visiting = Vec::new();
        run_job_layer(&jobs, k, &mut layers, &mut visiting);
    }
    jobs.sort_by_key(|j| *layers.get(j.get("job_key").and_then(|v| v.as_str()).unwrap_or("")).unwrap_or(&0));
    status_list.extend(job_statuses.iter().map(String::as_str));
    let status = engine::aggregate_run_status(&status_list);
    let gate_rows = sqlx::query(
        "SELECT g.build_id, g.step_index, g.step_name, g.required_approvers, g.timeout_secs, g.created_at, \
                b.job_key, b.job_name, b.resolved_steps_json, b.job_def_json, COALESCE(p.steps_json, '') AS pipeline_steps_json \
         FROM approval_gate g \
         JOIN build b ON b.id = g.build_id \
         LEFT JOIN pipeline p ON p.id = b.pipeline_id \
         WHERE b.run_id = $1 AND g.status = 'pending' AND b.status = 'waiting_approval' \
         ORDER BY g.created_at ASC",
    )
    .bind(&id)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let pending_approvals: Vec<Value> = gate_rows
        .iter()
        .map(|gr| {
            let sidx = db::col_i64(gr, "step_index");
            let sname_stored = db::col_str(gr, "step_name");
            let sname = if !sname_stored.trim().is_empty() {
                sname_stored
            } else {
                let raw = db::col_str(gr, "resolved_steps_json");
                let src = if !raw.is_empty() {
                    raw
                } else {
                    serde_json::from_str::<Value>(&db::col_str(gr, "job_def_json"))
                        .ok()
                        .and_then(|v| v.get("steps").cloned())
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| db::col_str(gr, "pipeline_steps_json"))
                };
                serde_json::from_str::<Value>(&src)
                    .ok()
                    .and_then(|v| v.as_array().and_then(|a| a.get(sidx.max(0) as usize)).and_then(|x| x.get("name")).and_then(Value::as_str).map(str::to_string))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("第 {} 步人工审批", sidx + 1))
            };
            let approvers: Vec<String> = serde_json::from_str(&db::col_str(gr, "required_approvers")).unwrap_or_default();
            let timeout_secs = db::col_i64(gr, "timeout_secs");
            json!({
                "build_id": db::col_str(gr, "build_id"),
                "job_key": db::col_str(gr, "job_key"),
                "job_name": db::col_str(gr, "job_name"),
                "step_index": sidx,
                "step_name": sname,
                "approvers": approvers,
                "timeout_secs": if timeout_secs <= 0 { 86400 } else { timeout_secs },
                "created_at": db::col_str(gr, "created_at"),
            })
        })
        .collect();
    let params: Value = serde_json::from_str(&db::col_str(r, "params_json")).unwrap_or(json!({}));
    json!({
        "id": id, "pipeline_id": db::col_str(r, "pipeline_id"), "pipeline_name": db::col_str(r, "pipeline_name_snap"),
        "project_id": db::col_str(r, "project_id"), "project_name": db::col_str(r, "project_name_snap"),
        "branch": db::col_str(r, "branch"), "commit_sha": run_commit_sha, "params": params,
        "status": status, "trigger_by": db::col_str(r, "trigger_by"),
        "created_at": db::col_str(r, "created_at"), "started_at": db::col_str(r, "started_at"), "finished_at": db::col_str(r, "finished_at"),
        "job_count": jobs.len(), "jobs": jobs,
        "pending_approvals": pending_approvals
    })
}

pub(super) async fn cancel_run(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("SELECT id FROM workflow_run WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("运行记录不存在"))?;
    let brows = sqlx::query("SELECT id, status FROM build WHERE run_id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let now = db::now_ts();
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
        .bind(&now).bind(&id).bind(&auth.tenant_id).execute(&s.db).await.ok();
    s.run_sources.cleanup(&id, &s.cfg.data_dir).await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "run.cancel", "workflow_run", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn list_runs(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let project_id = q.get("project_id").cloned().unwrap_or_default();
    let limit: i64 = q.get("limit").and_then(|v| v.parse::<i64>().ok()).unwrap_or(50).clamp(1, 200);
    let rows = if project_id.is_empty() {
        sqlx::query("SELECT * FROM workflow_run WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT $2").bind(&auth.tenant_id).bind(limit).fetch_all(&s.db).await?
    } else {
        sqlx::query("SELECT * FROM workflow_run WHERE tenant_id = $1 AND project_id = $2 ORDER BY created_at DESC LIMIT $3").bind(&auth.tenant_id).bind(&project_id).bind(limit).fetch_all(&s.db).await?
    };
    let mut out = Vec::new();
    for r in &rows { out.push(run_with_jobs(&s, r).await); }
    Ok(Json(Value::Array(out)))
}

pub(super) async fn get_run(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let r = sqlx::query("SELECT * FROM workflow_run WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("运行记录不存在"))?;
    Ok(Json(run_with_jobs(&s, &r).await))
}

pub(super) const BLD_COLS: &[&str] = &["id", "pipeline_id", "project_id", "commit_sha", "branch", "status", "trigger_by", "workdir", "started_at", "finished_at"];

pub(super) async fn list_builds(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let status = q.get("status").cloned().unwrap_or_default();
    // shortcut: 任务区统计一次最多读 5000 条构建，超过后需要服务端聚合接口
    let limit: i64 = q.get("limit").and_then(|v| v.parse::<i64>().ok()).unwrap_or(100).clamp(1, 5000);
    let rows = if status.is_empty() {
        sqlx::query("SELECT b.*, COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name, COALESCE(NULLIF(b.target_kind_snap, ''), p.target_kind, '') AS target_kind FROM build b LEFT JOIN pipeline p ON p.id = b.pipeline_id LEFT JOIN project pr ON pr.id = b.project_id WHERE b.tenant_id = $1 ORDER BY b.started_at DESC LIMIT $2")
            .bind(&auth.tenant_id).bind(limit).fetch_all(&s.db).await?
    } else {
        sqlx::query("SELECT b.*, COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name, COALESCE(NULLIF(b.target_kind_snap, ''), p.target_kind, '') AS target_kind FROM build b LEFT JOIN pipeline p ON p.id = b.pipeline_id LEFT JOIN project pr ON pr.id = b.project_id WHERE b.tenant_id = $1 AND b.status = $2 ORDER BY b.started_at DESC LIMIT $3")
            .bind(&auth.tenant_id).bind(&status).bind(limit).fetch_all(&s.db).await?
    };
    let mut arr: Vec<Value> = rows.iter().map(|r| db::row_json(r, BLD_COLS)).collect();
    for (i, r) in rows.iter().enumerate() {
        arr[i]["pipeline_name"] = json!(db::col_str(r, "pipeline_name"));
        arr[i]["project_name"] = json!(db::col_str(r, "project_name"));
        arr[i]["target_kind"] = json!(db::col_str(r, "target_kind"));
        arr[i]["job_name"] = json!(db::col_str(r, "job_name"));
        arr[i]["job_key"] = json!(db::col_str(r, "job_key"));
        arr[i]["run_id"] = json!(db::col_str(r, "run_id"));
    }
    Ok(Json(Value::Array(arr)))
}

pub(super) async fn get_build(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let row = sqlx::query("SELECT b.*, COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, p.steps_json, COALESCE(NULLIF(b.target_kind_snap, ''), p.target_kind, '') AS target_kind, p.target_server, COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name FROM build b LEFT JOIN pipeline p ON p.id = b.pipeline_id LEFT JOIN project pr ON pr.id = b.project_id WHERE b.id = $1 AND b.tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("构建不存在"))?;
    let mut b = db::row_json(&row, BLD_COLS);
    b["pipeline_name"] = json!(db::col_str(&row, "pipeline_name"));
    b["project_name"] = json!(db::col_str(&row, "project_name"));
    b["target_kind"] = json!(db::col_str(&row, "target_kind"));
    b["job_name"] = json!(db::col_str(&row, "job_name"));
    b["job_key"] = json!(db::col_str(&row, "job_key"));
    b["run_id"] = json!(db::col_str(&row, "run_id"));
    b["target_server"] = json!(db::col_str(&row, "target_server"));
    b["triggerBy"] = b.get("trigger_by").cloned().unwrap_or(Value::Null);
    b["startedAt"] = b.get("started_at").cloned().unwrap_or(Value::Null);
    b["finishedAt"] = b.get("finished_at").cloned().unwrap_or(Value::Null);
    b["steps_state"] = serde_json::from_str::<Value>(&db::col_str(&row, "steps_state")).unwrap_or(json!([]));
    let resolved_raw = db::col_str(&row, "resolved_steps_json");
    let job_steps = serde_json::from_str::<Value>(&db::col_str(&row, "job_def_json")).ok()
        .and_then(|v| v.get("steps").cloned());
    let meta_src = if !resolved_raw.is_empty() { resolved_raw }
        else if let Some(steps) = job_steps { steps.to_string() }
        else { db::col_str(&row, "steps_json") };
    let steps_meta: Value = serde_json::from_str(&meta_src).unwrap_or(json!([]));
    b["steps_meta"] = steps_meta;
    b["params"] = serde_json::from_str::<Value>(&db::col_str(&row, "params_json")).unwrap_or(json!({}));
    b["parent_build_id"] = json!(db::col_opt(&row, "parent_build_id"));

    let lrows = sqlx::query("SELECT seq, ts, stream, line, step_name FROM build_log WHERE build_id = $1 ORDER BY seq ASC LIMIT 5000").bind(&id).fetch_all(&s.db).await?;
    let logs: Vec<Value> = lrows.iter().map(|r| json!({ "seq": db::col_i64(r, "seq"), "ts": db::col_str(r, "ts"), "stream": db::col_str(r, "stream"), "line": db::col_str(r, "line"), "step_name": db::col_str(r, "step_name") })).collect();
    let arows = sqlx::query("SELECT id, name, size, sha256, storage, path FROM artifact WHERE build_id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_all(&s.db).await?;
    let arts: Vec<Value> = arows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "size": db::col_i64(r, "size"),
        "size_text": format!("{} KiB", (db::col_i64(r, "size") + 1023) / 1024), "sha256": db::col_str(r, "sha256"), "storage": db::col_str(r, "storage"), "path": db::col_str(r, "path")
    })).collect();
    let grows = sqlx::query("SELECT step_index, step_name, status, approver, comment, required_approvers, timeout_secs, created_at, decided_at FROM approval_gate WHERE build_id = $1 ORDER BY step_index ASC").bind(&id).fetch_all(&s.db).await.unwrap_or_default();
    let approval_gates: Vec<Value> = grows.iter().map(|r| {
        let reqs: Vec<String> = serde_json::from_str(&db::col_str(r, "required_approvers")).unwrap_or_default();
        let ts = db::col_i64(r, "timeout_secs");
        json!({
            "step_index": db::col_i64(r, "step_index"),
            "step_name": db::col_str(r, "step_name"),
            "status": db::col_str(r, "status"),
            "approver": db::col_opt(r, "approver"),
            "comment": db::col_str(r, "comment"),
            "required_approvers": reqs,
            "timeout_secs": if ts <= 0 { 86400 } else { ts },
            "created_at": db::col_str(r, "created_at"),
            "decided_at": db::col_opt(r, "decided_at"),
        })
    }).collect();
    Ok(Json(json!({ "build": b, "logs": logs, "artifacts": arts, "approval_gates": approval_gates })))
}

pub(super) async fn stream_logs(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Sse<impl Stream<Item = Result<Event, std::convert::Infallible>>>> {
    let mut rx = s.log_tx.subscribe();
    let exists = sqlx::query("SELECT id FROM build WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?;
    if exists.is_none() { return Err(AppError::not_found("构建不存在")); }
    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&msg) {
                        if v.get("build_id").and_then(|b| b.as_str()) == Some(id.as_str()) {
                            yield Ok(Event::default().data(msg));
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    yield Ok(Event::default().data(json!({ "lagged": n }).to_string()));
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

pub(super) async fn cancel_build(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT status, run_id FROM build WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("构建不存在"))?;
    let st = db::col_str(&row, "status");
    let now = db::now_ts();
    if matches!(st.as_str(), "queued" | "waiting_approval") {
        sqlx::query("UPDATE build SET status = 'canceled', finished_at = $1 WHERE id = $2").bind(&now).bind(&id).execute(&s.db).await?;
        sqlx::query("UPDATE approval_gate SET status = 'canceled', decided_at = $1, comment = CASE WHEN comment = '' THEN '运行已取消' ELSE comment END WHERE build_id = $2 AND status = 'pending'")
            .bind(&now).bind(&id).execute(&s.db).await.ok();
        let rid = db::col_str(&row, "run_id");
        if !rid.is_empty() {
            engine::refresh_run_status(&s, &rid).await;
        }
    }
    if let Some(f) = s.cancel.lock().await.get(&id) { f.store(true, std::sync::atomic::Ordering::Relaxed); }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "build.cancel", "build", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct RetryReq { from_failed: Option<bool> }

pub(super) async fn retry_build(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, body: Option<Json<RetryReq>>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT * FROM build WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("构建不存在"))?;
    // job 构建（多 Job 链路里的单个任务）：像 GitHub Actions 一样只重跑该任务，新建单 job 的 run 聚合结果，不污染原 run
    if !db::col_str(&row, "run_id").is_empty() {
        let old_job_key = db::col_str(&row, "job_key");
        // 画布/工作流被编辑后重跑：按 job_key 重新解析当前最新任务定义（而不是沿用旧快照），改了步骤/目标服务器后立即生效
        let prow = sqlx::query("SELECT p.*, pr.default_branch, pr.name AS project_name FROM pipeline p JOIN project pr ON pr.id = p.project_id WHERE p.id = $1 AND p.tenant_id = $2")
            .bind(db::col_str(&row, "pipeline_id")).bind(&auth.tenant_id).fetch_optional(&s.db).await?
            .ok_or_else(|| AppError::bad("所属流水线已不存在，无法重跑该任务"))?;
        let jobs = resolve_pipeline_jobs(&s, &auth.tenant_id, &prow, &db::col_str(&row, "branch")).await?;
        let job = jobs.iter().find(|j| j.key == old_job_key || (!j.job_key.is_empty() && j.job_key == old_job_key))
            .ok_or_else(|| AppError::bad(format!("当前工作流中已不存在任务「{}」（可能已改名或删除），请重新运行整个工作流", db::col_str(&row, "job_name"))))?;
        let inherited_tk = db::col_str(&prow, "target_kind");
        let inherited_ts = db::col_str(&prow, "target_server");
        let mut tk = if job.target.trim().is_empty() { inherited_tk.clone() } else { job.target.trim().to_lowercase() };
        if tk.is_empty() { tk = "local".into(); }
        let ts = if tk == "agent" {
            let sel = if !job.server.trim().is_empty() { job.server.trim().to_string() } else { inherited_ts.clone() };
            if sel.is_empty() { return Err(AppError::bad(format!("job「{}」target 为 agent 但未指定探针或标签", job.name))); }
            sel
        } else if !job.server.trim().is_empty() {
            let srow = sqlx::query("SELECT id FROM server WHERE tenant_id = $1 AND (id = $2 OR name = $2) LIMIT 1")
                .bind(&auth.tenant_id).bind(job.server.trim()).fetch_optional(&s.db).await?;
            db::col_str(&srow.ok_or_else(|| AppError::bad(format!("服务器「{}」不存在", job.server)))?, "id")
        } else if tk == "ssh" { inherited_ts.clone() } else { String::new() };
        if !["local", "docker", "ssh", "agent", "remote"].contains(&tk.as_str()) { return Err(AppError::bad(format!("不支持的 target: {tk}"))); }
        if tk == "ssh" && ts.is_empty() { return Err(AppError::bad(format!("job「{}」target 为 ssh 但未指定 server", job.name))); }
        let jd = json!({
            "steps": job.steps, "toolchain": job.toolchain, "env": job.env, "artifacts": job.artifacts,
            "target_kind": tk, "target_server": ts, "needs": [], "checkout": job.checkout,
            "checkout_mode": job.checkout_mode
        });
        let job_key = if job.key.is_empty() { old_job_key.clone() } else { job.key.clone() };
        let job_name = if job.name.trim().is_empty() { db::col_str(&row, "job_name") } else { job.name.clone() };
        let run_id = db::new_id();
        let now = db::now_ts();
        sqlx::query("INSERT INTO workflow_run (id, tenant_id, pipeline_id, project_id, branch, trigger_by, params_json, status, job_count, created_at, started_at, pipeline_name_snap, project_name_snap) VALUES ($1,$2,$3,$4,$5,$6,$7,'running',1,$8,$9,$10,$11)")
            .bind(&run_id).bind(&auth.tenant_id).bind(db::col_str(&row, "pipeline_id")).bind(db::col_str(&row, "project_id"))
            .bind(db::col_str(&row, "branch")).bind(&auth.actor()).bind(db::col_str(&row, "params_json"))
            .bind(&now).bind(&now).bind(db::col_str(&row, "pipeline_name_snap")).bind(db::col_str(&row, "project_name_snap"))
            .execute(&s.db).await?;
        let params: Value = serde_json::from_str(&db::col_str(&row, "params_json")).unwrap_or(json!({}));
        let bid = engine::create_build(&s, &auth.tenant_id, &db::col_str(&row, "pipeline_id"), &db::col_str(&row, "project_id"),
            &db::col_str(&row, "branch"), &db::col_str(&row, "commit_sha"), &auth.actor(), &params, Some(&id), None, 0).await?;
        sqlx::query("UPDATE build SET run_id = $1, job_key = $2, job_name = $3, job_def_json = $4, target_kind_snap = $5 WHERE id = $6")
            .bind(&run_id).bind(&job_key).bind(&job_name).bind(jd.to_string()).bind(&tk).bind(&bid).execute(&s.db).await?;
        db::audit(&s.db, &auth.tenant_id, &auth.actor(), "build.retry", "build", &bid, "ok", &format!("rerun job of {id} in run {run_id}")).await;
        engine::spawn_run_scheduler(s.clone(), run_id.clone());
        return Ok(Json(json!({ "build_id": bid, "run_id": run_id })));
    }
    let wd = db::col_str(&row, "workdir");
    let ws_ready = !wd.is_empty() && std::path::Path::new(&wd).is_dir() && std::fs::read_dir(&wd).map(|mut i| i.next().is_some()).unwrap_or(false);
    // 构建结束会清理工作区：若已清理则退化为全量重跑
    let from_failed = body.and_then(|b| b.from_failed).unwrap_or(false) && ws_ready;
    let (workdir_override, _) = if from_failed {
        let prev_states: Vec<engine::StepState> = serde_json::from_str(&db::col_str(&row, "steps_state")).unwrap_or_default();
        let prefix: Vec<engine::StepState> = prev_states.into_iter().take_while(|s| s.status == "succeeded").collect();
        let new_id = db::new_id();
        sqlx::query("INSERT INTO build (id, tenant_id, pipeline_id, project_id, commit_sha, branch, status, trigger_by, params_json, parent_build_id, workdir, steps_state, started_at) VALUES ($1, $2, $3, $4, $5, $6, 'queued', $7, $8, $9, $10, $11, $12)")
            .bind(&new_id).bind(&auth.tenant_id).bind(db::col_str(&row, "pipeline_id")).bind(db::col_str(&row, "project_id"))
            .bind(db::col_str(&row, "commit_sha")).bind(db::col_str(&row, "branch")).bind(&auth.actor()).bind(&db::col_str(&row, "params_json"))
            .bind(&id).bind(&wd).bind(serde_json::to_string(&prefix).unwrap_or_else(|_| "[]".into())).bind(db::now_ts()).execute(&s.db).await?;
        db::audit(&s.db, &auth.tenant_id, &auth.actor(), "build.retry", "build", &new_id, "ok", &format!("from_failed of {id}")).await;
        engine::spawn_build(s.clone(), new_id.clone());
        return Ok(Json(json!({ "build_id": new_id })));
    } else { (None, 0) };
    let params: Value = serde_json::from_str(&db::col_str(&row, "params_json")).unwrap_or(json!({}));
    let bid = engine::create_build(&s, &auth.tenant_id, &db::col_str(&row, "pipeline_id"), &db::col_str(&row, "project_id"),
        &db::col_str(&row, "branch"), &db::col_str(&row, "commit_sha"), &auth.actor(), &params, Some(&id), workdir_override, 0).await?;
    engine::spawn_build(s.clone(), bid.clone());
    Ok(Json(json!({ "build_id": bid })))
}

pub(super) async fn list_artifacts(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let bid = q.get("build_id").cloned().unwrap_or_default();
    let rows = if bid.is_empty() {
        sqlx::query("SELECT * FROM artifact WHERE tenant_id = $1 ORDER BY build_id DESC LIMIT 100").bind(&auth.tenant_id).fetch_all(&s.db).await
    } else {
        sqlx::query("SELECT * FROM artifact WHERE tenant_id = $1 AND build_id = $2").bind(&auth.tenant_id).bind(&bid).fetch_all(&s.db).await
    }?;
    let list: Vec<Value> = rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "build_id": db::col_str(r, "build_id"), "name": db::col_str(r, "name"),
        "size": db::col_i64(r, "size"), "sha256": db::col_str(r, "sha256"), "storage": db::col_str(r, "storage"), "path": db::col_str(r, "path")
    })).collect();
    Ok(Json(Value::Array(list)))
}

pub(super) async fn download_artifact(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Response> {
    let row = sqlx::query("SELECT name, path FROM artifact WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("制品不存在"))?;
    let path = db::col_str(&row, "path");
    let canon = std::fs::canonicalize(&path).map_err(|_| AppError::not_found("制品文件不存在或已被清理"))?;
    let root = std::fs::canonicalize(&s.cfg.data_dir).map_err(|_| AppError::internal("data_dir error"))?;
    if !canon.starts_with(&root) { return Err(AppError::forbidden("非法制品路径")); }
    let file = tokio::fs::File::open(&canon).await.map_err(|e| AppError::internal(e.to_string()))?;
    let stream = tokio_util::io::ReaderStream::new(file);
    let body = Body::from_stream(stream);
    let name = db::col_str(&row, "name").replace('"', "");
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))
        .body(body).unwrap())
}

