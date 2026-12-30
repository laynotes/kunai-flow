use super::*;

// ─────────────── 统一审批中心（工作流节点审批 + 环境部署审批） ───────────────

pub(super) fn can_approve_step(auth: &Auth, approvers: &[String]) -> bool {
    if auth.role == "viewer" {
        return false;
    }
    if auth.role == "admin" {
        return true;
    }
    let role_key = format!("role:{}", auth.role);
    approvers.iter().any(|a| a == &auth.username || a == &role_key)
}

fn can_approve_deployment(auth: &Auth) -> bool {
    auth.role == "admin"
}

fn sanitize_comment(raw: Option<&str>) -> String {
    raw.unwrap_or("")
        .trim()
        .chars()
        .take(500)
        .collect::<String>()
}

fn format_artifact_size(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else {
        format!("{} B", bytes.max(0))
    }
}

fn resolve_step_name_fallback(
    stored: &str,
    step_index: i64,
    resolved_steps_json: &str,
    job_def_json: &str,
    pipeline_steps_json: &str,
) -> String {
    let trimmed = stored.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let idx = step_index.max(0) as usize;
    let try_extract = |raw: &str| -> Option<String> {
        if raw.trim().is_empty() {
            return None;
        }
        let v: Value = serde_json::from_str(raw).ok()?;
        let arr = v.as_array()?;
        arr.get(idx)
            .and_then(|s| s.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    if let Some(n) = try_extract(resolved_steps_json) {
        return n;
    }
    if !job_def_json.trim().is_empty() {
        if let Ok(jd) = serde_json::from_str::<Value>(job_def_json) {
            if let Some(arr) = jd.get("steps").and_then(Value::as_array) {
                if let Some(n) = arr
                    .get(idx)
                    .and_then(|s| s.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return n.to_string();
                }
            }
        }
    }
    if let Some(n) = try_extract(pipeline_steps_json) {
        return n;
    }
    format!("第 {} 步人工审批", step_index + 1)
}

fn workflow_row_to_item(r: &sqlx::postgres::PgRow, auth: &Auth) -> Value {
    let build_id = db::col_str(r, "build_id");
    let step_index = db::col_i64(r, "step_index");
    let build_status = db::col_str(r, "build_status");
    let gate_status = db::col_str(r, "gate_status");
    let status = if gate_status == "pending" && build_status != "waiting_approval" {
        if matches!(build_status.as_str(), "running" | "queued") {
            "pending".to_string()
        } else {
            "canceled".to_string()
        }
    } else {
        gate_status
    };
    let approvers: Vec<String> =
        serde_json::from_str(&db::col_str(r, "required_approvers")).unwrap_or_default();
    let step_name = resolve_step_name_fallback(
        &db::col_str(r, "step_name"),
        step_index,
        &db::col_str(r, "resolved_steps_json"),
        &db::col_str(r, "job_def_json"),
        &db::col_str(r, "pipeline_steps_json"),
    );
    let project_name = db::col_str(r, "project_name");
    let pipeline_name = db::col_str(r, "pipeline_name");
    let job_name = db::col_str(r, "job_name");
    let title = if !pipeline_name.is_empty() && !job_name.is_empty() && job_name != pipeline_name {
        format!("{pipeline_name} · {job_name} · {step_name}")
    } else if !pipeline_name.is_empty() {
        format!("{pipeline_name} · {step_name}")
    } else {
        step_name.clone()
    };
    let timeout_secs = db::col_i64(r, "timeout_secs").max(0);
    let can_approve = status == "pending" && can_approve_step(auth, &approvers);
    json!({
        "id": format!("wf:{build_id}:{step_index}"),
        "kind": "workflow",
        "status": status,
        "title": title,
        "build_id": build_id,
        "step_index": step_index,
        "step_name": step_name,
        "build_status": build_status,
        "run_id": db::col_str(r, "run_id"),
        "pipeline_id": db::col_str(r, "pipeline_id"),
        "pipeline_name": pipeline_name,
        "project_id": db::col_str(r, "project_id"),
        "project_name": project_name,
        "job_name": job_name,
        "branch": db::col_str(r, "branch"),
        "commit_sha": db::col_str(r, "commit_sha"),
        "trigger_by": db::col_str(r, "trigger_by"),
        "approvers": approvers,
        "can_approve": can_approve,
        "timeout_secs": if timeout_secs == 0 { 86400 } else { timeout_secs },
        "created_at": db::col_str(r, "created_at"),
        "decided_at": db::col_opt(r, "decided_at"),
        "approver": db::col_opt(r, "approver"),
        "comment": db::col_str(r, "comment"),
        "deployment_id": "",
        "environment_id": "",
        "env_name": "",
        "env_type": "",
        "strategy": "",
    })
}

fn deployment_row_to_item(r: &sqlx::postgres::PgRow, auth: &Auth) -> Value {
    let dep_id = db::col_str(r, "id");
    let dep_status = db::col_str(r, "status");
    let status = if dep_status == "awaiting_approval" {
        "pending"
    } else if dep_status == "canceled" {
        "rejected"
    } else {
        "approved"
    };
    let project_name = db::col_str(r, "project_name");
    let env_name = db::col_str(r, "env_name");
    let env_type = db::col_str(r, "env_type");
    let env_label = if env_type.is_empty() {
        env_name.clone()
    } else {
        format!("{env_name} ({env_type})")
    };
    let title = if !env_label.is_empty() {
        format!("部署至 {env_label}")
    } else {
        "环境部署审批".to_string()
    };
    let can_approve = status == "pending" && can_approve_deployment(auth);
    let decided_at = if status == "pending" {
        None
    } else {
        db::col_opt(r, "decided_at")
    };
    json!({
        "id": format!("dep:{dep_id}"),
        "kind": "deployment",
        "status": status,
        "title": title,
        "build_id": db::col_str(r, "build_id"),
        "step_index": 0,
        "step_name": env_label,
        "build_status": dep_status,
        "run_id": db::col_str(r, "run_id"),
        "pipeline_id": db::col_str(r, "pipeline_id"),
        "pipeline_name": db::col_str(r, "pipeline_name"),
        "project_id": db::col_str(r, "project_id"),
        "project_name": project_name,
        "job_name": db::col_str(r, "job_name"),
        "branch": db::col_str(r, "branch"),
        "commit_sha": db::col_str(r, "commit_sha"),
        "trigger_by": db::col_str(r, "deployed_by"),
        "approvers": ["role:admin"],
        "can_approve": can_approve,
        "timeout_secs": 0,
        "created_at": db::col_str(r, "created_at"),
        "decided_at": decided_at,
        "approver": db::col_opt(r, "approved_by"),
        "comment": db::col_str(r, "approval_comment"),
        "deployment_id": dep_id,
        "environment_id": db::col_str(r, "environment_id"),
        "env_name": env_name,
        "env_type": env_type,
        "strategy": db::col_str(r, "strategy"),
    })
}

async fn fetch_all_approval_items(
    s: &Arc<AppState>,
    auth: &Auth,
) -> Result<Vec<Value>, AppError> {
    let wf_rows = sqlx::query(
        "SELECT g.build_id, g.step_index, g.status AS gate_status, g.approver, g.created_at, g.decided_at, \
                g.required_approvers, g.step_name, g.timeout_secs, g.comment, \
                b.status AS build_status, b.trigger_by, b.run_id, b.pipeline_id, b.project_id, \
                b.branch, \
                COALESCE(NULLIF(b.commit_sha, ''), (SELECT b2.commit_sha FROM build b2 WHERE b2.run_id = b.run_id AND b.run_id != '' AND COALESCE(b2.commit_sha, '') != '' LIMIT 1), '') AS commit_sha, \
                b.job_name, b.resolved_steps_json, b.job_def_json, \
                COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, \
                COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name, \
                COALESCE(p.steps_json, '') AS pipeline_steps_json \
         FROM approval_gate g \
         JOIN build b ON b.id = g.build_id \
         LEFT JOIN pipeline p ON p.id = b.pipeline_id \
         LEFT JOIN project pr ON pr.id = b.project_id \
         WHERE b.tenant_id = $1 \
         ORDER BY g.created_at DESC \
         LIMIT 300",
    )
    .bind(&auth.tenant_id)
    .fetch_all(&s.db)
    .await?;

    let dep_rows = sqlx::query(
        "SELECT d.id, d.build_id, d.project_id, d.environment_id, d.status, d.strategy, \
                d.deployed_by, d.approved_by, d.approval_comment, d.created_at, \
                COALESCE(NULLIF(d.approved_at, ''), d.finished_at, d.created_at) AS decided_at, \
                COALESCE(e.name, '') AS env_name, COALESCE(e.env_type, '') AS env_type, \
                COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name, \
                COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, \
                COALESCE(b.pipeline_id, '') AS pipeline_id, \
                COALESCE(b.run_id, '') AS run_id, \
                COALESCE(b.job_name, '') AS job_name, \
                COALESCE(b.branch, '') AS branch, \
                COALESCE(b.commit_sha, '') AS commit_sha \
         FROM deployment d \
         LEFT JOIN environment e ON e.id = d.environment_id \
         LEFT JOIN project pr ON pr.id = d.project_id \
         LEFT JOIN build b ON b.id = d.build_id \
         LEFT JOIN pipeline p ON p.id = b.pipeline_id \
         WHERE d.tenant_id = $1 \
           AND (d.status = 'awaiting_approval' OR (d.approved_by IS NOT NULL AND d.approved_by != '')) \
         ORDER BY d.created_at DESC \
         LIMIT 300",
    )
    .bind(&auth.tenant_id)
    .fetch_all(&s.db)
    .await?;

    let mut items = Vec::with_capacity(wf_rows.len() + dep_rows.len());
    for r in &wf_rows {
        items.push(workflow_row_to_item(r, auth));
    }
    for r in &dep_rows {
        items.push(deployment_row_to_item(r, auth));
    }
    Ok(items)
}

pub(super) async fn decide_step_approval(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Path(id): Path<String>,
    Json(req): Json<StepApprovalReq>,
) -> ApiResult<Json<Value>> {
    let gate = sqlx::query(
        "SELECT g.status, g.required_approvers FROM approval_gate g \
         JOIN build b ON b.id = g.build_id \
         WHERE g.build_id = $1 AND g.step_index = $2 AND b.tenant_id = $3",
    )
    .bind(&id)
    .bind(req.step_index)
    .bind(&auth.tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let gate = gate.ok_or_else(|| AppError::bad("该节点不在待审批状态（可能已处理）"))?;
    if db::col_str(&gate, "status") != "pending" {
        return Err(AppError::bad("该节点不在待审批状态（可能已处理）"));
    }
    let approvers: Vec<String> =
        serde_json::from_str(&db::col_str(&gate, "required_approvers")).unwrap_or_default();
    if !can_approve_step(&auth, &approvers) {
        return Err(AppError::forbidden(
            "当前账号无权审批该节点：需为节点指定审批人，或团队管理员",
        ));
    }
    let comment = sanitize_comment(req.comment.as_deref());
    if !req.approve && comment.is_empty() {
        // 允许旧调用方不传 comment，但在审批中心前端强制必填；后端仅限长清洗
    }
    let r = sqlx::query(
        "UPDATE approval_gate SET status = $1, approver = $2, decided_at = $3, comment = $4 \
         WHERE build_id = $5 AND step_index = $6 AND status = 'pending'",
    )
    .bind(if req.approve { "approved" } else { "rejected" })
    .bind(&auth.username)
    .bind(db::now_ts())
    .bind(&comment)
    .bind(&id)
    .bind(req.step_index)
    .execute(&s.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::bad("该节点不在待审批状态（可能已处理）"));
    }
    let detail = if comment.is_empty() {
        format!("step_index={} approve={}", req.step_index, req.approve)
    } else {
        format!(
            "step_index={} approve={} comment={}",
            req.step_index, req.approve, comment
        )
    };
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "build.step_approval",
        "build",
        &id,
        if req.approve { "ok" } else { "denied" },
        &detail,
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct StepApprovalReq {
    step_index: i64,
    approve: bool,
    comment: Option<String>,
}

pub(super) async fn pending_approvals(
    State(s): State<Arc<AppState>>,
    auth: Auth,
) -> ApiResult<Json<Value>> {
    let mut items: Vec<Value> = fetch_all_approval_items(&s, &auth)
        .await?
        .into_iter()
        .filter(|it| it["status"] == "pending")
        .collect();
    items.sort_by(|a, b| {
        b["created_at"]
            .as_str()
            .unwrap_or("")
            .cmp(a["created_at"].as_str().unwrap_or(""))
    });
    Ok(Json(Value::Array(items)))
}

pub(super) async fn list_approvals(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let scope = q.get("scope").map(String::as_str).unwrap_or("pending");
    let kind_filter = q.get("kind").map(String::as_str).unwrap_or("all");
    let project_filter = q.get("project_id").map(String::as_str).unwrap_or("").trim();
    let decision_filter = q.get("decision").map(String::as_str).unwrap_or("").trim();
    let kw = q
        .get("q")
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(100)
        .clamp(1, 300);

    let all = fetch_all_approval_items(&s, &auth).await?;
    let mut mine_cnt = 0usize;
    let mut pending_cnt = 0usize;
    let mut wf_pending_cnt = 0usize;
    let mut dep_pending_cnt = 0usize;
    let mut history_cnt = 0usize;

    for it in &all {
        if it["status"] == "pending" {
            pending_cnt += 1;
            if it["can_approve"].as_bool().unwrap_or(false) {
                mine_cnt += 1;
            }
            if it["kind"] == "workflow" {
                wf_pending_cnt += 1;
            } else {
                dep_pending_cnt += 1;
            }
        } else {
            history_cnt += 1;
        }
    }

    let mut filtered: Vec<Value> = all
        .into_iter()
        .filter(|it| {
            let st = it["status"].as_str().unwrap_or("");
            let scope_ok = match scope {
                "mine" => st == "pending" && it["can_approve"].as_bool().unwrap_or(false),
                "pending" => st == "pending",
                "history" => st != "pending",
                "all" => true,
                _ => st == "pending",
            };
            if !scope_ok {
                return false;
            }
            if kind_filter != "all" && !kind_filter.is_empty() && it["kind"].as_str() != Some(kind_filter) {
                return false;
            }
            if !project_filter.is_empty() && it["project_id"].as_str() != Some(project_filter) {
                return false;
            }
            if !decision_filter.is_empty() && scope == "history" && st != decision_filter {
                return false;
            }
            if !kw.is_empty() {
                let hay = [
                    it["project_name"].as_str().unwrap_or(""),
                    it["pipeline_name"].as_str().unwrap_or(""),
                    it["title"].as_str().unwrap_or(""),
                    it["step_name"].as_str().unwrap_or(""),
                    it["env_name"].as_str().unwrap_or(""),
                    it["trigger_by"].as_str().unwrap_or(""),
                    it["branch"].as_str().unwrap_or(""),
                    it["approver"].as_str().unwrap_or(""),
                    it["comment"].as_str().unwrap_or(""),
                    it["build_id"].as_str().unwrap_or(""),
                    it["deployment_id"].as_str().unwrap_or(""),
                ]
                .join(" ")
                .to_lowercase();
                if !hay.contains(&kw) {
                    return false;
                }
            }
            true
        })
        .collect();

    if scope == "history" {
        filtered.sort_by(|a, b| {
            let ta = a["decided_at"]
                .as_str()
                .or_else(|| a["created_at"].as_str())
                .unwrap_or("");
            let tb = b["decided_at"]
                .as_str()
                .or_else(|| b["created_at"].as_str())
                .unwrap_or("");
            tb.cmp(ta)
        });
    } else {
        filtered.sort_by(|a, b| {
            b["created_at"]
                .as_str()
                .unwrap_or("")
                .cmp(a["created_at"].as_str().unwrap_or(""))
        });
    }
    filtered.truncate(limit);

    Ok(Json(json!({
        "counts": {
            "mine": mine_cnt,
            "pending": pending_cnt,
            "workflow_pending": wf_pending_cnt,
            "deployment_pending": dep_pending_cnt,
            "history": history_cnt,
        },
        "items": filtered,
    })))
}

pub(super) async fn get_approval_detail(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let kind = q.get("kind").map(String::as_str).unwrap_or("");
    if kind == "workflow" {
        let build_id = q
            .get("build_id")
            .cloned()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| AppError::bad("缺少 build_id"))?;
        let step_index = q
            .get("step_index")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        let row = sqlx::query(
            "SELECT g.build_id, g.step_index, g.status AS gate_status, g.approver, g.created_at, g.decided_at, \
                    g.required_approvers, g.step_name, g.timeout_secs, g.comment, \
                    b.status AS build_status, b.trigger_by, b.run_id, b.pipeline_id, b.project_id, \
                    b.branch, \
                    COALESCE(NULLIF(b.commit_sha, ''), (SELECT b2.commit_sha FROM build b2 WHERE b2.run_id = b.run_id AND b.run_id != '' AND COALESCE(b2.commit_sha, '') != '' LIMIT 1), '') AS commit_sha, \
                    b.job_name, b.resolved_steps_json, b.job_def_json, b.params_json, \
                    COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, \
                    COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name, \
                    COALESCE(p.steps_json, '') AS pipeline_steps_json \
             FROM approval_gate g \
             JOIN build b ON b.id = g.build_id \
             LEFT JOIN pipeline p ON p.id = b.pipeline_id \
             LEFT JOIN project pr ON pr.id = b.project_id \
             WHERE g.build_id = $1 AND g.step_index = $2 AND b.tenant_id = $3",
        )
        .bind(&build_id)
        .bind(step_index)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(|| AppError::not_found("审批记录不存在"))?;

        let item = workflow_row_to_item(&row, &auth);
        let run_id = db::col_str(&row, "run_id");
        let params: Value =
            serde_json::from_str(&db::col_str(&row, "params_json")).unwrap_or(json!({}));

        let run_info = if !run_id.is_empty() {
            if let Ok(Some(rr)) = sqlx::query(
                "SELECT * FROM workflow_run WHERE id = $1 AND tenant_id = $2",
            )
            .bind(&run_id)
            .bind(&auth.tenant_id)
            .fetch_optional(&s.db)
            .await
            {
                let mut rv = run_with_jobs(&s, &rr).await;
                // 裁剪 steps_state / steps_meta，只保留决策所需摘要
                if let Some(jobs) = rv.get_mut("jobs").and_then(Value::as_array_mut) {
                    for j in jobs {
                        if let Some(obj) = j.as_object_mut() {
                            obj.remove("steps_meta");
                        }
                    }
                }
                rv
            } else {
                Value::Null
            }
        } else {
            Value::Null
        };

        let arows = if !run_id.is_empty() {
            sqlx::query(
                "SELECT a.id, a.build_id, a.name, a.size, a.sha256, b.job_name \
                 FROM artifact a JOIN build b ON b.id = a.build_id \
                 WHERE b.run_id = $1 AND a.tenant_id = $2 \
                 ORDER BY b.started_at ASC, a.name ASC \
                 LIMIT 50",
            )
            .bind(&run_id)
            .bind(&auth.tenant_id)
            .fetch_all(&s.db)
            .await
            .unwrap_or_default()
        } else {
            sqlx::query(
                "SELECT a.id, a.build_id, a.name, a.size, a.sha256, b.job_name \
                 FROM artifact a JOIN build b ON b.id = a.build_id \
                 WHERE a.build_id = $1 AND a.tenant_id = $2 \
                 ORDER BY a.name ASC \
                 LIMIT 50",
            )
            .bind(&build_id)
            .bind(&auth.tenant_id)
            .fetch_all(&s.db)
            .await
            .unwrap_or_default()
        };
        let artifacts: Vec<Value> = arows
            .iter()
            .map(|r| {
                let sz = db::col_i64(r, "size");
                json!({
                    "id": db::col_str(r, "id"),
                    "build_id": db::col_str(r, "build_id"),
                    "name": db::col_str(r, "name"),
                    "size": sz,
                    "size_text": format_artifact_size(sz),
                    "sha256": db::col_str(r, "sha256"),
                    "job_name": db::col_str(r, "job_name"),
                })
            })
            .collect();

        let lrows = sqlx::query(
            "SELECT seq, ts, stream, line, step_name FROM build_log \
             WHERE build_id = $1 ORDER BY seq DESC LIMIT 25",
        )
        .bind(&build_id)
        .fetch_all(&s.db)
        .await
        .unwrap_or_default();
        let mut recent_logs: Vec<Value> = lrows
            .iter()
            .map(|r| {
                json!({
                    "seq": db::col_i64(r, "seq"),
                    "ts": db::col_str(r, "ts"),
                    "stream": db::col_str(r, "stream"),
                    "line": db::col_str(r, "line"),
                    "step_name": db::col_str(r, "step_name"),
                })
            })
            .collect();
        recent_logs.reverse();

        return Ok(Json(json!({
            "kind": "workflow",
            "item": item,
            "params": params,
            "run": run_info,
            "artifacts": artifacts,
            "recent_logs": recent_logs,
        })));
    }

    if kind == "deployment" {
        let dep_id = q
            .get("deployment_id")
            .cloned()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| AppError::bad("缺少 deployment_id"))?;
        let row = sqlx::query(
            "SELECT d.id, d.build_id, d.project_id, d.environment_id, d.status, d.strategy, \
                    d.deployed_by, d.approved_by, d.approval_comment, d.error, d.created_at, d.finished_at, \
                    COALESCE(NULLIF(d.approved_at, ''), d.finished_at, d.created_at) AS decided_at, \
                    COALESCE(e.name, '') AS env_name, COALESCE(e.env_type, '') AS env_type, \
                    COALESCE(e.config_json, '{}') AS env_config_json, \
                    COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name, \
                    COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name, \
                    COALESCE(b.pipeline_id, '') AS pipeline_id, \
                    COALESCE(b.run_id, '') AS run_id, \
                    COALESCE(b.job_name, '') AS job_name, \
                    COALESCE(b.branch, '') AS branch, \
                    COALESCE(b.commit_sha, '') AS commit_sha, \
                    COALESCE(b.status, '') AS target_build_status, \
                    COALESCE(b.trigger_by, '') AS target_build_trigger_by, \
                    COALESCE(b.started_at, '') AS target_build_started_at \
             FROM deployment d \
             LEFT JOIN environment e ON e.id = d.environment_id \
             LEFT JOIN project pr ON pr.id = d.project_id \
             LEFT JOIN build b ON b.id = d.build_id \
             LEFT JOIN pipeline p ON p.id = b.pipeline_id \
             WHERE d.id = $1 AND d.tenant_id = $2",
        )
        .bind(&dep_id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(|| AppError::not_found("部署审批记录不存在"))?;

        let item = deployment_row_to_item(&row, &auth);
        let env_id = db::col_str(&row, "environment_id");
        let build_id = db::col_str(&row, "build_id");
        let env_cfg: Value =
            serde_json::from_str(&db::col_str(&row, "env_config_json")).unwrap_or(json!({}));

        let live_row = sqlx::query(
            "SELECT d.id, d.build_id, d.deployed_by, d.approved_by, d.created_at, d.finished_at, \
                    COALESCE(b.branch, '') AS branch, COALESCE(b.commit_sha, '') AS commit_sha \
             FROM deployment d LEFT JOIN build b ON b.id = d.build_id \
             WHERE d.environment_id = $1 AND d.tenant_id = $2 AND d.status = 'succeeded' AND d.id != $3 \
             ORDER BY d.created_at DESC LIMIT 1",
        )
        .bind(&env_id)
        .bind(&auth.tenant_id)
        .bind(&dep_id)
        .fetch_optional(&s.db)
        .await
        .ok()
        .flatten();
        let current_live = live_row.map(|r| {
            json!({
                "id": db::col_str(&r, "id"),
                "build_id": db::col_str(&r, "build_id"),
                "branch": db::col_str(&r, "branch"),
                "commit_sha": db::col_str(&r, "commit_sha"),
                "deployed_by": db::col_str(&r, "deployed_by"),
                "approved_by": db::col_opt(&r, "approved_by"),
                "at": db::col_opt(&r, "finished_at").unwrap_or_else(|| db::col_str(&r, "created_at")),
            })
        });

        let arows = sqlx::query(
            "SELECT id, build_id, name, size, sha256 FROM artifact \
             WHERE build_id = $1 AND tenant_id = $2 ORDER BY name ASC LIMIT 50",
        )
        .bind(&build_id)
        .bind(&auth.tenant_id)
        .fetch_all(&s.db)
        .await
        .unwrap_or_default();
        let artifacts: Vec<Value> = arows
            .iter()
            .map(|r| {
                let sz = db::col_i64(r, "size");
                json!({
                    "id": db::col_str(r, "id"),
                    "build_id": db::col_str(r, "build_id"),
                    "name": db::col_str(r, "name"),
                    "size": sz,
                    "size_text": format_artifact_size(sz),
                    "sha256": db::col_str(r, "sha256"),
                })
            })
            .collect();

        return Ok(Json(json!({
            "kind": "deployment",
            "item": item,
            "deployment": {
                "id": dep_id,
                "status": db::col_str(&row, "status"),
                "strategy": db::col_str(&row, "strategy"),
                "error": db::col_opt(&row, "error"),
                "deployed_by": db::col_str(&row, "deployed_by"),
                "approved_by": db::col_opt(&row, "approved_by"),
                "approval_comment": db::col_str(&row, "approval_comment"),
                "created_at": db::col_str(&row, "created_at"),
                "finished_at": db::col_opt(&row, "finished_at"),
            },
            "environment": {
                "id": env_id,
                "name": db::col_str(&row, "env_name"),
                "env_type": db::col_str(&row, "env_type"),
                "config": env_cfg,
            },
            "target_build": {
                "id": build_id,
                "status": db::col_str(&row, "target_build_status"),
                "branch": db::col_str(&row, "branch"),
                "commit_sha": db::col_str(&row, "commit_sha"),
                "trigger_by": db::col_str(&row, "target_build_trigger_by"),
                "started_at": db::col_str(&row, "target_build_started_at"),
            },
            "current_live": current_live,
            "artifacts": artifacts,
        })));
    }

    Err(AppError::bad("不支持的审批类型，需为 workflow 或 deployment"))
}
