use super::*;

// ─────────────── Build Failure AI Root-Cause Diagnosis ───────────────

pub fn parse_diagnosis_json(raw: &str) -> (String, String, String, Vec<String>) {
    let trimmed = raw.trim();
    let candidate = if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let body_start = after.find('\n').map(|i| i + 1).unwrap_or(0);
        let body = &after[body_start..];
        if let Some(end) = body.find("```") {
            body[..end].trim()
        } else {
            body.trim()
        }
    } else if let (Some(l), Some(r)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if r > l { &trimmed[l..=r] } else { trimmed }
    } else {
        trimmed
    };

    if let Ok(v) = serde_json::from_str::<Value>(candidate) {
        let category = v.get("category").and_then(Value::as_str).unwrap_or("综合分析").trim().to_string();
        let summary = v.get("summary").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let root_cause = v.get("root_cause").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let suggestions: Vec<String> = v
            .get("suggestions")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if !summary.is_empty() || !root_cause.is_empty() {
            return (
                if category.is_empty() { "综合分析".into() } else { category },
                if summary.is_empty() { root_cause.lines().next().unwrap_or("构建失败诊断").to_string() } else { summary },
                if root_cause.is_empty() { trimmed.to_string() } else { root_cause },
                suggestions,
            );
        }
    }

    let first_line = trimmed
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("```"))
        .unwrap_or("已完成构建失败分析")
        .chars()
        .take(120)
        .collect::<String>();
    ("综合分析".into(), first_line, trimmed.to_string(), Vec::new())
}

fn diagnosis_row_to_json(r: &sqlx::postgres::PgRow) -> Value {
    let suggestions: Vec<String> = serde_json::from_str(&db::col_str(r, "suggestions_json")).unwrap_or_default();
    json!({
        "build_id": db::col_str(r, "build_id"),
        "trace_id": db::col_str(r, "trace_id"),
        "model": db::col_str(r, "model"),
        "category": db::col_str(r, "category"),
        "summary": db::col_str(r, "summary"),
        "root_cause": db::col_str(r, "root_cause"),
        "suggestions": suggestions,
        "raw_markdown": db::col_str(r, "raw_markdown"),
        "created_by": db::col_str(r, "created_by"),
        "created_at": db::col_str(r, "created_at"),
    })
}

pub async fn get_build_diagnosis(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let exists = sqlx::query("SELECT id FROM build WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::not_found("构建不存在"));
    }
    let row = sqlx::query("SELECT * FROM build_diagnosis WHERE build_id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?;
    Ok(Json(json!({ "diagnosis": row.as_ref().map(diagnosis_row_to_json) })))
}

#[derive(Deserialize, Default)]
pub struct DiagnoseBuildReq {
    pub force: Option<bool>,
}

pub async fn run_build_diagnosis(
    s: &Arc<AppState>,
    tenant_id: &str,
    id: &str,
    force: bool,
    actor: &str,
    allow_local_cli: bool,
) -> ApiResult<(Value, bool)> {
    let brow = sqlx::query(
        "SELECT b.*, COALESCE(NULLIF(b.pipeline_name_snap, ''), p.name, '') AS pipeline_name,
                COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name
         FROM build b
         LEFT JOIN pipeline p ON p.id = b.pipeline_id
         LEFT JOIN project pr ON pr.id = b.project_id
         WHERE b.id = $1 AND b.tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::not_found("构建不存在"))?;

    if !force {
        if let Some(cached) = sqlx::query("SELECT * FROM build_diagnosis WHERE build_id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?
        {
            return Ok((diagnosis_row_to_json(&cached), true));
        }
    }

    let steps_state: Vec<Value> = serde_json::from_str(&db::col_str(&brow, "steps_state")).unwrap_or_default();
    let failed_steps: Vec<String> = steps_state
        .iter()
        .filter(|st| st.get("status").and_then(Value::as_str) == Some("failed"))
        .filter_map(|st| st.get("name").and_then(Value::as_str).map(String::from))
        .collect();

    let mut log_rows = Vec::new();
    if let Some(first_failed) = failed_steps.first() {
        if let Ok(rows) = sqlx::query(
            "SELECT seq, stream, step_name, line FROM (
               SELECT seq, stream, step_name, line FROM build_log
               WHERE build_id = $1 AND step_name = $2 ORDER BY seq DESC LIMIT 120
             ) sub ORDER BY seq ASC",
        )
        .bind(id)
        .bind(first_failed)
        .fetch_all(&s.db)
        .await
        {
            log_rows.extend(rows);
        }
    }
    if let Ok(tail_rows) = sqlx::query(
        "SELECT seq, stream, step_name, line FROM (
           SELECT seq, stream, step_name, line FROM build_log
           WHERE build_id = $1 ORDER BY seq DESC LIMIT 80
         ) sub ORDER BY seq ASC",
    )
    .bind(id)
    .fetch_all(&s.db)
    .await
    {
        let mut seen: std::collections::HashSet<i64> = log_rows.iter().map(|r| db::col_i64(r, "seq")).collect();
        for r in tail_rows {
            if seen.insert(db::col_i64(&r, "seq")) {
                log_rows.push(r);
            }
        }
    }
    log_rows.sort_by_key(|r| db::col_i64(r, "seq"));
    let log_excerpt: String = log_rows
        .iter()
        .map(|r| {
            let st_name = db::col_str(r, "step_name");
            let line = db::col_str(r, "line");
            if st_name.is_empty() { line } else { format!("[{st_name}] {line}") }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let log_excerpt = crate::call_logs::sanitize_detail(&log_excerpt, 8000);

    let pipeline_name = db::col_str(&brow, "pipeline_name");
    let project_name = db::col_str(&brow, "project_name");
    let branch = db::col_str(&brow, "branch");
    let status_s = db::col_str(&brow, "status");
    let run_id = db::col_str(&brow, "run_id");
    let params_json = db::col_str(&brow, "params_json");

    let system_prompt = "你是资深的 CI/CD 与 SRE 故障诊断专家。请根据构建元数据与失败日志给出简洁、准确、可执行的根因诊断。仅输出严格 JSON（不要多余前后缀解释）：\n{\"category\":\"依赖/编译/权限/网络/脚本/配置/环境/其他之一\",\"summary\":\"一句话根因结论（<=45字）\",\"root_cause\":\"具体根因分析与关键日志证据\",\"suggestions\":[\"具体修复建议或排查命令1\",\"具体修复建议或排查命令2\",\"...\"]}";
    let user_prompt = format!(
        "项目：{project_name}\n工作流：{pipeline_name}\n分支：{branch}\n状态：{status_s}\n失败步骤：{}\n触发参数：{params_json}\n\n关键日志（末尾截取）：\n{}",
        if failed_steps.is_empty() { "未标记".into() } else { failed_steps.join(", ") },
        if log_excerpt.trim().is_empty() { "（无日志输出）".into() } else { log_excerpt }
    );

    let (raw_reply, trace_id, model_name) = complete_for_tenant_traced_with_policy(
        s,
        tenant_id,
        system_prompt,
        &user_prompt,
        "Build AI Diagnosis",
        actor,
        "build.diagnose",
        &run_id,
        allow_local_cli,
    )
    .await
    .map_err(AppError::bad)?;

    let (category, summary, root_cause, suggestions) = parse_diagnosis_json(&raw_reply);
    let now = db::now_ts();
    let sug_json = serde_json::to_string(&suggestions).unwrap_or_else(|_| "[]".into());
    sqlx::query(
        "INSERT INTO build_diagnosis (build_id, tenant_id, trace_id, model, category, summary, root_cause, suggestions_json, raw_markdown, created_by, created_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
         ON CONFLICT (build_id) DO UPDATE SET
           trace_id = EXCLUDED.trace_id,
           model = EXCLUDED.model,
           category = EXCLUDED.category,
           summary = EXCLUDED.summary,
           root_cause = EXCLUDED.root_cause,
           suggestions_json = EXCLUDED.suggestions_json,
           raw_markdown = EXCLUDED.raw_markdown,
           created_by = EXCLUDED.created_by,
           created_at = EXCLUDED.created_at",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&trace_id)
    .bind(&model_name)
    .bind(&category)
    .bind(&summary)
    .bind(&root_cause)
    .bind(&sug_json)
    .bind(&raw_reply)
    .bind(actor)
    .bind(&now)
    .execute(&s.db)
    .await?;

    db::audit(
        &s.db,
        tenant_id,
        actor,
        "build.ai_diagnose",
        "build",
        id,
        "ok",
        &format!("trace={trace_id} category={category}"),
    )
    .await;

    let saved = sqlx::query("SELECT * FROM build_diagnosis WHERE build_id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .fetch_one(&s.db)
        .await?;
    Ok((diagnosis_row_to_json(&saved), false))
}

pub async fn diagnose_build(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<DiagnoseBuildReq>>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let force = body.and_then(|b| b.force).unwrap_or(false);
    let (diagnosis, cached) = run_build_diagnosis(&s, &auth.tenant_id, &id, force, &auth.actor(), auth.role == "admin").await?;
    Ok(Json(json!({ "diagnosis": diagnosis, "cached": cached })))
}

