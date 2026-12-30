use super::*;

// ─────────────── Workflow Context Builder & YAML Preview ───────────────

pub fn extract_workflow_yaml(markdown: &str) -> Option<String> {
    let mut best_tagged: Option<String> = None;
    let mut best_plain: Option<String> = None;
    let mut rest = markdown;
    while let Some(open_idx) = rest.find("```") {
        let after_ticks = &rest[open_idx + 3..];
        let Some(nl_idx) = after_ticks.find('\n') else {
            break;
        };
        let lang = after_ticks[..nl_idx].trim().to_ascii_lowercase();
        let body_start = &after_ticks[nl_idx + 1..];
        let Some(close_idx) = body_start.find("```") else {
            break;
        };
        let body = body_start[..close_idx].trim();
        let looks_like_wf = body.contains("\njobs:")
            || body.starts_with("jobs:")
            || body.contains("\nsteps:")
            || body.starts_with("steps:");
        if looks_like_wf {
            if matches!(lang.as_str(), "yaml" | "yml") {
                best_tagged = Some(body.to_string());
            } else if lang.is_empty() {
                best_plain = Some(body.to_string());
            }
        }
        rest = &body_start[close_idx + 3..];
    }
    best_tagged.or(best_plain)
}

async fn build_workflow_preview(
    s: &Arc<AppState>,
    tenant_id: &str,
    yaml: &str,
) -> (Option<Value>, Option<Value>) {
    let wf_name = crate::workflow::yaml_workflow_name(yaml).unwrap_or_else(|| "工作流".into());
    let inputs = crate::workflow::yaml_dispatch_inputs(yaml);
    let jobs_res = crate::workflow::yaml_to_workflow_jobs(yaml);
    let summary = match jobs_res {
        Ok(jobs) => {
            let total_steps: usize = jobs.iter().map(|j| j.steps.len()).sum();
            let job_items: Vec<Value> = jobs
                .iter()
                .map(|j| {
                    let step_items: Vec<Value> = j
                        .steps
                        .iter()
                        .map(|st| {
                            json!({
                                "name": st.get("name").and_then(Value::as_str).unwrap_or("步骤"),
                                "kind": st.get("kind").and_then(Value::as_str).unwrap_or("shell"),
                            })
                        })
                        .collect();
                    json!({
                        "key": if j.key.is_empty() { "main" } else { &j.key },
                        "name": j.name,
                        "target": if j.target.is_empty() { "local" } else { &j.target },
                        "server": j.server,
                        "needs": j.needs,
                        "steps": step_items,
                    })
                })
                .collect();
            Some(json!({
                "name": wf_name,
                "jobs_count": jobs.len(),
                "steps_count": total_steps,
                "inputs_count": inputs.len(),
                "inputs": inputs.iter().filter_map(|i| i.get("key").and_then(Value::as_str)).collect::<Vec<_>>(),
                "jobs": job_items,
            }))
        }
        Err(err) => {
            return (
                None,
                Some(json!({
                    "ok": false,
                    "errors": [format!("YAML 解析失败: {err}")],
                    "warnings": [],
                    "levels": [],
                    "job_stages": [],
                    "toolchain_report": [],
                    "steps_count": 0,
                    "jobs_count": 0
                })),
            );
        }
    };
    let dry_run = match evaluate_dry_run(
        s,
        tenant_id,
        DryRunReq {
            yaml: Some(yaml.to_string()),
            ..Default::default()
        },
    )
    .await
    {
        Ok(v) => Some(v),
        Err(e) => Some(json!({
            "ok": false,
            "errors": [e.msg],
            "warnings": [],
            "levels": [],
            "job_stages": [],
            "toolchain_report": [],
            "steps_count": 0,
            "jobs_count": 0
        })),
    };
    (summary, dry_run)
}

async fn build_workflow_system_prompt(
    s: &Arc<AppState>,
    tenant_id: &str,
    project_id: &str,
    workflow_name: &str,
    current_yaml: &str,
) -> String {
    let mut sections = Vec::new();
    sections.push(
        "你是 KunAIFlow（鲲流）的工作流编排 AI 助手。请始终用简洁清晰的中文回答。\n\
当用户要求创建、生成、修改或修复工作流时，请在回复中输出 **恰好一个** 完整可直接应用的 ```yaml ... ``` 代码块。\n\
绝对不要伪造不存在的 GitHub Actions（例如 actions/checkout@v4），也不要编造环境中不存在的 server_id 或 action_id。\n\
如果只是回答概念问题或用户尚未给出足够信息，可直接文字说明并简要追问。"
            .to_string(),
    );

    sections.push(
        "## KunAIFlow YAML 规范（必须严格遵守）\n\
顶层结构：\n\
- `name`: 工作流名称\n\
- `on.workflow_dispatch.inputs`: 可选，手动触发参数，每项支持 `key`, `description`/`label`, `type`(string/text/textarea/number/boolean/choice), `required`, `default`, `options`\n\
- `jobs.<job_key>`: 每个分支包含：\n\
  - `name`: 分支中文名\n\
  - `target`: `local` | `docker` | `ssh` | `agent`\n\
  - `server`: target 为 `ssh` 时填服务器 id/名称；target 为 `agent` 时填探针 id 或 `label:标签1,标签2`\n\
  - `needs`: 上游分支 job_key 数组（自动形成并行/串行拓扑）\n\
  - `checkout`: 可选 bool（false 表示免拉代码）\n\
  - `checkout_mode`: 可选 `server` | `node`\n\
  - `toolchain`: 可选对象，如 `{ jdk: \"17\", maven: \"3.9\", node: \"20\", rust: \"stable\", go: \"1.23\" }`\n\
  - `env`: 可选对象，引用凭据写法为 `MY_TOKEN: \"cred:凭据名\"`\n\
  - `artifacts`: 可选数组，如 `[\"target/*.jar\", \"dist/*\"]`\n\
  - `steps`: 步骤数组\n\
步骤（9 类节点）：\n\
1. `shell`：直接写 `run: <命令>`，可选 `shell: bash|powershell|pwsh|cmd`\n\
2. `deploy`：`uses: deploy`，`with: { cmd: \"<脚本>\" }`，可选 `shell`\n\
3. `upload`：`uses: kunai/upload`，`with: { server_id: \"<真实服务器ID>\", local: \"dist/*\", remote_dir: \"/opt/app\" }`\n\
4. `health_check`：`uses: health-check`，`with: { url: \"http://...\", services: [\"app\"] }`\n\
5. `run_tests`：`uses: api-test`，`with: { base_url: \"http://...\" }`\n\
6. `ai_api_test`：`uses: ai-test`，`with: { openapi: \"openapi.yaml\", base_url: \"http://...\" }`\n\
7. `ui_test`：`uses: ui-test`，`with: { script: \"tests/smoke.spec.ts\" }`\n\
8. `remote_action`：`uses: remote-action`，`with: { action_id: \"<真实探针动作ID>\", ...参数 }`\n\
9. `approval`：`uses: approval`，`with: { approvers: [\"用户名\"] }`（留空=任意管理员审批）\n\
步骤通用字段：`name`, `if`（如 `inputs.ENV == 'prod'`、`success()`、`always()`）, `timeout`(秒), `retries`, `continueOnError`。\n\
变量语法：触发入参 `${inputs.KEY}`，环境变量 `${{ env.KEY }}`。"
            .to_string(),
    );

    let mut env_lines = Vec::new();
    if !workflow_name.trim().is_empty() {
        env_lines.push(format!("- 当前工作流名称：{}", workflow_name.trim()));
    }
    if !project_id.trim().is_empty() {
        if let Ok(Some(p)) = sqlx::query(
            "SELECT name, repo_url, local_dir, default_branch, checkout_mode, note FROM project WHERE id = $1 AND tenant_id = $2",
        )
        .bind(project_id)
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await
        {
            env_lines.push(format!(
                "- 所属项目：{} | 默认分支: {} | 源码拉取默认: {} | 仓库: {} | 本地目录: {}{}",
                db::col_str(&p, "name"),
                db::col_str(&p, "default_branch"),
                db::col_str(&p, "checkout_mode"),
                db::col_str(&p, "repo_url"),
                db::col_str(&p, "local_dir"),
                {
                    let note = db::col_str(&p, "note");
                    if note.trim().is_empty() { String::new() } else { format!(" | 备注: {note}") }
                }
            ));
        }
    }

    if let Ok(servers) = sqlx::query(
        "SELECT id, name, protocol, host, remote_dir FROM server WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 40",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !servers.is_empty() {
            let list: Vec<String> = servers
                .iter()
                .map(|r| {
                    format!(
                        "  - id=`{}` name=`{}` proto=`{}` host=`{}` remote_dir=`{}`",
                        db::col_str(r, "id"),
                        db::col_str(r, "name"),
                        db::col_str(r, "protocol"),
                        db::col_str(r, "host"),
                        db::col_str(r, "remote_dir")
                    )
                })
                .collect();
            env_lines.push(format!("- 可用服务器（不含密码）：\n{}", list.join("\n")));
        }
    }

    if let Ok(agents) = sqlx::query(
        "SELECT id, name, status, os, arch, labels_json, security_mode, capabilities_json FROM agent WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 30",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !agents.is_empty() {
            let mut list = Vec::new();
            for r in &agents {
                let id = db::col_str(r, "id");
                let live_online = s.agents.is_online(&id).await;
                let live_caps = s.agents.get_capabilities(&id).await;
                let db_status = db::col_str(r, "status");
                let status = if db_status == "disabled" {
                    "disabled"
                } else if live_online {
                    "online"
                } else {
                    "offline"
                };
                let labels: Vec<String> =
                    serde_json::from_str(&db::col_str(r, "labels_json")).unwrap_or_default();
                let caps: Value = live_caps
                    .and_then(|c| serde_json::to_value(c).ok())
                    .unwrap_or_else(|| {
                        serde_json::from_str(&db::col_str(r, "capabilities_json"))
                            .unwrap_or(json!({}))
                    });
                let plugins: Vec<String> = caps
                    .get("plugins")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .flat_map(|p| {
                                let pid = p.get("id").and_then(Value::as_str).unwrap_or("");
                                p.get("actions")
                                    .and_then(Value::as_array)
                                    .map(|acts| {
                                        acts.iter()
                                            .filter_map(|a| {
                                                a.get("id")
                                                    .and_then(Value::as_str)
                                                    .map(|aid| format!("{pid}:{aid}"))
                                            })
                                            .collect::<Vec<_>>()
                                    })
                                    .unwrap_or_default()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let tcs: Vec<String> = caps
                    .get("toolchains")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|t| {
                                let tool = t.get("tool").and_then(Value::as_str)?;
                                let ver = t.get("version").and_then(Value::as_str).unwrap_or("");
                                Some(format!("{tool}:{ver}"))
                            })
                            .take(12)
                            .collect()
                    })
                    .unwrap_or_default();
                list.push(format!(
                    "  - id=`{id}` name=`{}` status={status} os={}/{} mode={} labels=[{}] toolchains=[{}] plugin_actions=[{}]",
                    db::col_str(r, "name"),
                    db::col_str(r, "os"),
                    db::col_str(r, "arch"),
                    db::col_str(r, "security_mode"),
                    labels.join(","),
                    tcs.join(","),
                    plugins.join(",")
                ));
            }
            env_lines.push(format!("- 可用探针节点 (agent)：\n{}", list.join("\n")));
        }
    }

    if let Ok(creds) = sqlx::query(
        "SELECT name, kind FROM credential WHERE tenant_id = $1 ORDER BY updated_at DESC LIMIT 40",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !creds.is_empty() {
            let list: Vec<String> = creds
                .iter()
                .map(|r| format!("{}({})", db::col_str(r, "name"), db::col_str(r, "kind")))
                .collect();
            env_lines.push(format!("- 可引用凭据名称（不含密文）：{}", list.join(", ")));
        }
    }

    if let Ok(members) = sqlx::query(
        "SELECT u.username, m.role FROM tenant_member m JOIN app_user u ON u.id = m.user_id WHERE m.tenant_id = $1 ORDER BY u.username LIMIT 30",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !members.is_empty() {
            let list: Vec<String> = members
                .iter()
                .map(|r| format!("{}({})", db::col_str(r, "username"), db::col_str(r, "role")))
                .collect();
            env_lines.push(format!("- 团队成员（用于 approval.approvers）：{}", list.join(", ")));
        }
    }

    if let Ok(tcs) = sqlx::query(
        "SELECT tool, path FROM toolchain_install WHERE tenant_id = $1 AND server_id = '' ORDER BY tool LIMIT 30",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    {
        if !tcs.is_empty() {
            let list: Vec<String> = tcs
                .iter()
                .map(|r| format!("{}:{}", db::col_str(r, "tool"), db::col_str(r, "path")))
                .collect();
            env_lines.push(format!("- 本机已登记工具链路径：{}", list.join(", ")));
        }
    }

    if !env_lines.is_empty() {
        sections.push(format!("## 当前租户真实环境资源\n{}", env_lines.join("\n")));
    }
    if !current_yaml.trim().is_empty() {
        let capped: String = current_yaml.chars().take(24_000).collect();
        sections.push(format!(
            "## 当前画布工作流 YAML（增量修改时请保留无关分支和步骤）\n```yaml\n{capped}\n```"
        ));
    }

    sections.join("\n\n")
}


// ─────────────── Chat Sessions & Messages ───────────────

#[derive(Deserialize)]
pub struct SessionListQuery {
    pub pipeline_id: Option<String>,
    pub q: Option<String>,
}

pub async fn list_sessions(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Query(query): Query<SessionListQuery>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let pid = query.pipeline_id.unwrap_or_default().trim().to_string();
    let keyword = query.q.unwrap_or_default().trim().to_lowercase();
    let rows = if pid.is_empty() {
        sqlx::query("SELECT * FROM ai_chat_session WHERE tenant_id = $1 ORDER BY updated_at DESC LIMIT 80")
            .bind(&auth.tenant_id)
            .fetch_all(&s.db)
            .await?
    } else {
        sqlx::query("SELECT * FROM ai_chat_session WHERE tenant_id = $1 AND pipeline_id = $2 ORDER BY updated_at DESC LIMIT 80")
            .bind(&auth.tenant_id)
            .bind(&pid)
            .fetch_all(&s.db)
            .await?
    };
    let mut out = Vec::new();
    for r in &rows {
        let title = db::col_str(r, "title");
        if !keyword.is_empty() && !title.to_lowercase().contains(&keyword) {
            continue;
        }
        out.push(db::row_json(
            r,
            &["id", "pipeline_id", "project_id", "title", "provider_label", "model", "created_at", "updated_at"],
        ));
    }
    Ok(Json(Value::Array(out)))
}

#[derive(Deserialize)]
pub struct CreateSessionReq {
    pub pipeline_id: Option<String>,
    pub project_id: Option<String>,
    pub title: Option<String>,
}

pub async fn create_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<CreateSessionReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let id = db::new_id();
    let now = db::now_ts();
    let title = req.title.unwrap_or_default().trim().to_string();
    let title = if title.is_empty() { "新对话".to_string() } else { title.chars().take(120).collect() };
    sqlx::query(
        "INSERT INTO ai_chat_session (id, tenant_id, pipeline_id, project_id, user_id, title, provider_label, model, created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,'','',$7,$8)",
    )
    .bind(&id)
    .bind(&auth.tenant_id)
    .bind(req.pipeline_id.unwrap_or_default().trim())
    .bind(req.project_id.unwrap_or_default().trim())
    .bind(&auth.user_id)
    .bind(&title)
    .bind(&now)
    .bind(&now)
    .execute(&s.db)
    .await?;
    let row = sqlx::query("SELECT * FROM ai_chat_session WHERE id = $1").bind(&id).fetch_one(&s.db).await?;
    Ok(Json(db::row_json(
        &row,
        &["id", "pipeline_id", "project_id", "title", "provider_label", "model", "created_at", "updated_at"],
    )))
}

pub async fn get_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let sess = sqlx::query("SELECT * FROM ai_chat_session WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(|| AppError::not_found("会话不存在"))?;
    let msgs = sqlx::query("SELECT * FROM ai_chat_message WHERE session_id = $1 AND tenant_id = $2 ORDER BY seq ASC")
        .bind(&id)
        .bind(&auth.tenant_id)
        .fetch_all(&s.db)
        .await?;
    let mut messages = Vec::with_capacity(msgs.len());
    for m in &msgs {
        let yaml = db::col_str(m, "workflow_yaml");
        let dry_run: Option<Value> = {
            let raw = db::col_str(m, "dry_run_json");
            if raw.trim().is_empty() { None } else { serde_json::from_str(&raw).ok() }
        };
        let workflow_summary = if !yaml.trim().is_empty() {
            crate::workflow::yaml_to_workflow_jobs(&yaml).ok().map(|jobs| {
                let inputs = crate::workflow::yaml_dispatch_inputs(&yaml);
                json!({
                    "name": crate::workflow::yaml_workflow_name(&yaml).unwrap_or_else(|| "工作流".into()),
                    "jobs_count": jobs.len(),
                    "steps_count": jobs.iter().map(|j| j.steps.len()).sum::<usize>(),
                    "inputs_count": inputs.len(),
                    "inputs": inputs.iter().filter_map(|i| i.get("key").and_then(Value::as_str)).collect::<Vec<_>>(),
                    "jobs": jobs.iter().map(|j| json!({
                        "key": if j.key.is_empty() { "main" } else { &j.key },
                        "name": j.name,
                        "target": if j.target.is_empty() { "local" } else { &j.target },
                        "server": j.server,
                        "needs": j.needs,
                        "steps": j.steps.iter().map(|st| json!({
                            "name": st.get("name").and_then(Value::as_str).unwrap_or("步骤"),
                            "kind": st.get("kind").and_then(Value::as_str).unwrap_or("shell"),
                        })).collect::<Vec<_>>(),
                    })).collect::<Vec<_>>(),
                })
            })
        } else {
            None
        };
        messages.push(json!({
            "id": db::col_str(m, "id"),
            "seq": db::col_i64(m, "seq"),
            "role": db::col_str(m, "role"),
            "content": db::col_str(m, "content"),
            "workflow_yaml": yaml,
            "workflow_summary": workflow_summary,
            "dry_run": dry_run,
            "trace_id": db::col_str(m, "trace_id"),
            "created_at": db::col_str(m, "created_at"),
        }));
    }
    Ok(Json(json!({
        "session": db::row_json(&sess, &["id", "pipeline_id", "project_id", "title", "provider_label", "model", "created_at", "updated_at"]),
        "messages": messages,
    })))
}

#[derive(Deserialize)]
pub struct UpdateSessionReq {
    pub title: String,
}

pub async fn update_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateSessionReq>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let title: String = req.title.trim().chars().take(120).collect();
    if title.is_empty() {
        return Err(AppError::bad("标题不能为空"));
    }
    let r = sqlx::query("UPDATE ai_chat_session SET title = $1, updated_at = $2 WHERE id = $3 AND tenant_id = $4")
        .bind(&title)
        .bind(db::now_ts())
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::not_found("会话不存在"));
    }
    Ok(Json(json!({ "ok": true, "title": title })))
}

pub async fn delete_session(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    sqlx::query("DELETE FROM ai_chat_message WHERE session_id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await?;
    sqlx::query("DELETE FROM ai_chat_session WHERE id = $1 AND tenant_id = $2")
        .bind(&id)
        .bind(&auth.tenant_id)
        .execute(&s.db)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

// ─────────────── Workflow Preview & SSE Chat ───────────────

#[derive(Deserialize)]
pub struct PreviewYamlReq {
    pub yaml: String,
}

pub async fn workflow_preview(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<PreviewYamlReq>,
) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let (summary, dry_run) = build_workflow_preview(&s, &auth.tenant_id, &req.yaml).await;
    Ok(Json(json!({
        "workflow_summary": summary,
        "dry_run": dry_run,
    })))
}

#[derive(Deserialize)]
pub struct WorkflowChatReq {
    pub session_id: Option<String>,
    pub pipeline_id: Option<String>,
    pub project_id: Option<String>,
    pub workflow_name: Option<String>,
    pub current_yaml: Option<String>,
    pub include_context: Option<bool>,
    pub message: String,
    pub mode: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub local_command: Option<String>,
    pub local_model: Option<String>,
    pub reasoning_effort: Option<String>,
}

struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum ChatTarget {
    Api(ResolvedApiProvider, String),
    LocalCli { cmd: String, model: String, effort: String, label: String },
}

/// 解析对话实际执行模式：非管理员永远禁止走服务端 local_cli，未显式传 local_cli 时强制回退 api
pub(crate) fn resolve_chat_mode(
    is_admin: bool,
    req_mode: Option<&str>,
    saved_mode: &str,
) -> Result<&'static str, &'static str> {
    let explicit = req_mode.map(str::trim).filter(|v| !v.is_empty());
    if !is_admin {
        if explicit == Some("local_cli") {
            return Err("服务端本地 CLI 仅管理员可用，请在模型选择器中切换为 API 模型");
        }
        return Ok("api");
    }
    let chosen = explicit.unwrap_or(saved_mode);
    if chosen == "local_cli" {
        Ok("local_cli")
    } else {
        Ok("api")
    }
}

pub async fn workflow_chat(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<WorkflowChatReq>,
) -> ApiResult<Response> {
    auth.require("member")?;
    let user_msg = req.message.trim().to_string();
    if user_msg.is_empty() {
        return Err(AppError::bad("消息内容不能为空"));
    }

    let is_admin = auth.role == "admin";
    let (saved_mode, saved_pid, saved_model, saved_lcmd, saved_lm, saved_eff) =
        load_tenant_ai_settings_row(&s, &auth.tenant_id).await?;
    let mode = resolve_chat_mode(is_admin, req.mode.as_deref(), &saved_mode)
        .map_err(AppError::forbidden)?;

    let target = if mode == "local_cli" {
        auth.require("admin")?;
        let cmd = req
            .local_command
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&saved_lcmd)
            .to_string();
        let (lbl, canon) = canonical_local_cli(&cmd)
            .ok_or_else(|| AppError::bad("请先在「AI 模型配置」中选择有效的本地 CLI"))?;
        let lm = req
            .local_model
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&saved_lm)
            .to_string();
        let eff = req
            .reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&saved_eff)
            .to_string();
        ChatTarget::LocalCli {
            cmd: canon.to_string(),
            model: lm,
            effort: eff,
            label: format!("本地 CLI · {lbl}"),
        }
    } else {
        let pid = req
            .provider_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&saved_pid);
        let mut resolved = if !pid.is_empty() {
            load_provider_resolved(&s, &auth.tenant_id, pid).await.map_err(AppError::bad)?
        } else {
            None
        };
        if resolved.is_none() {
            if let Ok(Some(first)) = sqlx::query("SELECT id FROM ai_provider WHERE tenant_id = $1 ORDER BY created_at ASC LIMIT 1")
                .bind(&auth.tenant_id)
                .fetch_optional(&s.db)
                .await
            {
                resolved = load_provider_resolved(&s, &auth.tenant_id, &db::col_str(&first, "id"))
                    .await
                    .map_err(AppError::bad)?;
            }
        }
        if let Some(p) = resolved {
            let model = req
                .model
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .or_else(|| (!saved_model.trim().is_empty() && saved_pid == p.id).then(|| saved_model.clone()))
                .or_else(|| (!p.default_model.trim().is_empty()).then(|| p.default_model.clone()))
                .or_else(|| p.models.first().cloned())
                .ok_or_else(|| AppError::bad("当前提供商尚未设置模型，请先在「AI 模型配置」中选择模型"))?;
            ChatTarget::Api(p, model)
        } else {
            match resolve_kunaiproxy_fallback(&s, &auth.tenant_id).await {
                Ok((p, m)) => ChatTarget::Api(p, m),
                Err(_) if !is_admin && saved_mode == "local_cli" => {
                    return Err(AppError::bad(
                        "当前团队默认使用服务端本地 CLI（仅管理员可用），且尚未配置 API 模型提供商；请联系管理员在「AI 与 MCP 中心」配置 API 提供商",
                    ));
                }
                Err(e) => return Err(AppError::bad(e)),
            }
        }
    };

    let (provider_label, model_label) = match &target {
        ChatTarget::Api(p, m) => (p.name.clone(), m.clone()),
        ChatTarget::LocalCli { cmd, model, label, .. } => (
            label.clone(),
            if model.is_empty() { format!("{cmd} (默认)") } else { model.clone() },
        ),
    };

    let pipeline_id = req.pipeline_id.unwrap_or_default().trim().to_string();
    let project_id = req.project_id.unwrap_or_default().trim().to_string();
    let now = db::now_ts();
    let (session_id, session_title) = if let Some(sid) = req.session_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        let sess = sqlx::query("SELECT id, title FROM ai_chat_session WHERE id = $1 AND tenant_id = $2")
            .bind(sid)
            .bind(&auth.tenant_id)
            .fetch_optional(&s.db)
            .await?
            .ok_or_else(|| AppError::not_found("会话不存在"))?;
        let mut title = db::col_str(&sess, "title");
        if title == "新对话" {
            title = user_msg.chars().take(28).collect();
        }
        sqlx::query("UPDATE ai_chat_session SET title = $1, provider_label = $2, model = $3, updated_at = $4 WHERE id = $5")
            .bind(&title)
            .bind(&provider_label)
            .bind(&model_label)
            .bind(&now)
            .bind(sid)
            .execute(&s.db)
            .await?;
        (sid.to_string(), title)
    } else {
        let sid = db::new_id();
        let title: String = user_msg.chars().take(28).collect();
        sqlx::query(
            "INSERT INTO ai_chat_session (id, tenant_id, pipeline_id, project_id, user_id, title, provider_label, model, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        )
        .bind(&sid)
        .bind(&auth.tenant_id)
        .bind(&pipeline_id)
        .bind(&project_id)
        .bind(&auth.user_id)
        .bind(&title)
        .bind(&provider_label)
        .bind(&model_label)
        .bind(&now)
        .bind(&now)
        .execute(&s.db)
        .await?;
        (sid, title)
    };

    let last_seq: i64 = sqlx::query("SELECT COALESCE(MAX(seq), 0) AS max_seq FROM ai_chat_message WHERE session_id = $1")
        .bind(&session_id)
        .fetch_one(&s.db)
        .await
        .map(|r| r.try_get::<i64, _>("max_seq").unwrap_or(0))
        .unwrap_or(0);
    let user_seq = last_seq + 1;
    let user_msg_id = db::new_id();
    sqlx::query(
        "INSERT INTO ai_chat_message (id, tenant_id, session_id, seq, role, content, workflow_yaml, dry_run_json, created_at)
         VALUES ($1,$2,$3,$4,'user',$5,'','',$6)",
    )
    .bind(&user_msg_id)
    .bind(&auth.tenant_id)
    .bind(&session_id)
    .bind(user_seq)
    .bind(&user_msg)
    .bind(&now)
    .execute(&s.db)
    .await?;

    let history_rows = sqlx::query(
        "SELECT role, content FROM ai_chat_message WHERE session_id = $1 AND tenant_id = $2 ORDER BY seq DESC LIMIT 20",
    )
    .bind(&session_id)
    .bind(&auth.tenant_id)
    .fetch_all(&s.db)
    .await?;
    let mut history: Vec<(String, String)> = history_rows
        .into_iter()
        .rev()
        .map(|r| (db::col_str(&r, "role"), db::col_str(&r, "content")))
        .collect();
    if history.is_empty() {
        history.push(("user".into(), user_msg.clone()));
    }

    let trace_id = crate::call_logs::new_ai_trace_id();
    let actor_name = auth.actor();
    let include_context = req.include_context.unwrap_or(true);
    let current_yaml = if include_context {
        req.current_yaml.unwrap_or_default()
    } else {
        String::new()
    };
    let ctx_started = std::time::Instant::now();
    let system_prompt = build_workflow_system_prompt(
        &s,
        &auth.tenant_id,
        &project_id,
        req.workflow_name.as_deref().unwrap_or(""),
        &current_yaml,
    )
    .await;
    let ctx_dur_ms = ctx_started.elapsed().as_millis() as i64;
    crate::call_logs::record_call(&s, crate::call_logs::RecordCallInput {
        tenant_id: auth.tenant_id.clone(),
        kind: "ai",
        trace_id: trace_id.clone(),
        seq: 1,
        direction: "outbound",
        client: "FlowEditor AI".into(),
        actor: actor_name.clone(),
        target: provider_label.clone(),
        action: "workflow.context".into(),
        model: model_label.clone(),
        transport: "internal".into(),
        status: "success",
        duration_ms: ctx_dur_ms,
        input_tokens: estimate_tokens(&system_prompt),
        summary: format!("构建上下文（携带画布={}，YAML {} 字符）", if include_context { "是" } else { "否" }, current_yaml.len()),
        request_detail: format!("pipeline_id={pipeline_id}\nproject_id={project_id}\ninclude_context={include_context}\nyaml_chars={}", current_yaml.len()),
        response_detail: format!("system_prompt_chars={}", system_prompt.chars().count()),
        ..Default::default()
    }).await;

    let (tx, mut rx) = mpsc::channel::<StreamEvt>(64);
    let tenant_id = auth.tenant_id.clone();
    let s_bg = s.clone();
    let sid_bg = session_id.clone();
    let assistant_seq = user_seq + 1;
    let assistant_msg_id = db::new_id();
    let amsg_id_bg = assistant_msg_id.clone();
    let trace_id_bg = trace_id.clone();
    let provider_label_bg = provider_label.clone();
    let model_label_bg = model_label.clone();
    let actor_bg = actor_name.clone();
    let user_msg_bg = user_msg.clone();

    let (result_tx, mut result_rx) = mpsc::channel::<Result<Value, String>>(1);

    let api_effort = req
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&saved_eff)
        .to_string();

    let join = tokio::spawn(async move {
        let llm_started = std::time::Instant::now();
        let transport_name = match &target {
            ChatTarget::Api(_, _) => "http-api",
            ChatTarget::LocalCli { .. } => "local-cli",
        };
        let prompt_chars_est: i64 = estimate_tokens(&system_prompt)
            + history.iter().map(|(_, c)| estimate_tokens(c)).sum::<i64>();
        let effort_note = if api_effort.is_empty() { "default" } else { api_effort.as_str() };
        let req_meta = format!(
            "transport={transport_name}\nprovider={provider_label_bg}\nmodel={model_label_bg}\neffort={effort_note}\nuser_message:\n{user_msg_bg}"
        );

        let llm_res = match target {
            ChatTarget::Api(provider, model) => {
                let mut msgs = Vec::with_capacity(history.len() + 1);
                msgs.push(json!({ "role": "system", "content": system_prompt }));
                for (role, content) in history {
                    let r = if role == "assistant" { "assistant" } else { "user" };
                    msgs.push(json!({ "role": r, "content": content }));
                }
                call_openai_chat(&provider, &model, msgs, true, (!api_effort.is_empty()).then_some(api_effort.as_str()), Some(&tx)).await
            }
            ChatTarget::LocalCli { cmd, model, effort, .. } => {
                let mut combined = format!("system:\n{system_prompt}\n\n");
                for (role, content) in history {
                    let r = if role == "assistant" { "assistant" } else { "user" };
                    combined.push_str(&format!("{r}:\n{content}\n\n"));
                }
                run_local_cli(&cmd, &model, &effort, &combined, Some(&tx))
                    .await
                    .map(|text| (text, String::new()))
            }
        };
        let llm_dur_ms = llm_started.elapsed().as_millis() as i64;

        match llm_res {
            Ok((content, reasoning)) => {
                let workflow_yaml = extract_workflow_yaml(&content).unwrap_or_default();
                let out_tokens = estimate_tokens(&content) + estimate_tokens(&reasoning);
                crate::call_logs::record_call(&s_bg, crate::call_logs::RecordCallInput {
                    tenant_id: tenant_id.clone(),
                    kind: "ai",
                    trace_id: trace_id_bg.clone(),
                    seq: 2,
                    direction: "outbound",
                    client: "FlowEditor AI".into(),
                    actor: actor_bg.clone(),
                    target: provider_label_bg.clone(),
                    action: "workflow.chat".into(),
                    model: model_label_bg.clone(),
                    transport: transport_name.into(),
                    status: "success",
                    duration_ms: llm_dur_ms,
                    input_tokens: prompt_chars_est,
                    output_tokens: out_tokens,
                    summary: if workflow_yaml.is_empty() {
                        format!("对话回复（{} 字符）", content.chars().count())
                    } else {
                        format!("生成工作流 YAML（{} 字符）", workflow_yaml.chars().count())
                    },
                    request_detail: req_meta,
                    response_detail: if reasoning.is_empty() {
                        content.clone()
                    } else {
                        format!("[reasoning: {} 字符]\n{content}", reasoning.chars().count())
                    },
                    ..Default::default()
                }).await;

                let (workflow_summary, dry_run) = if !workflow_yaml.is_empty() {
                    let dr_started = std::time::Instant::now();
                    let pair = build_workflow_preview(&s_bg, &tenant_id, &workflow_yaml).await;
                    let dr_dur_ms = dr_started.elapsed().as_millis() as i64;
                    let dr_ok = pair.1.as_ref().and_then(|v| v.get("ok")).and_then(Value::as_bool).unwrap_or(false);
                    let err_cnt = pair.1.as_ref().and_then(|v| v.get("errors")).and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    let warn_cnt = pair.1.as_ref().and_then(|v| v.get("warnings")).and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    crate::call_logs::record_call(&s_bg, crate::call_logs::RecordCallInput {
                        tenant_id: tenant_id.clone(),
                        kind: "ai",
                        trace_id: trace_id_bg.clone(),
                        seq: 3,
                        direction: "inbound",
                        client: "FlowEditor AI".into(),
                        actor: actor_bg.clone(),
                        target: provider_label_bg.clone(),
                        action: "workflow.dry_run".into(),
                        model: model_label_bg.clone(),
                        transport: "internal".into(),
                        status: if dr_ok { "success" } else { "failure" },
                        duration_ms: dr_dur_ms,
                        summary: if dr_ok {
                            format!("预检通过（{} 警告）", warn_cnt)
                        } else {
                            format!("预检失败（{} 错误，{} 警告）", err_cnt, warn_cnt)
                        },
                        request_detail: workflow_yaml.clone(),
                        response_detail: pair.1.as_ref().and_then(|v| serde_json::to_string_pretty(v).ok()).unwrap_or_default(),
                        ..Default::default()
                    }).await;
                    pair
                } else {
                    (None, None)
                };
                let dry_run_json = dry_run
                    .as_ref()
                    .and_then(|v| serde_json::to_string(v).ok())
                    .unwrap_or_default();
                let ts = db::now_ts();
                let _ = sqlx::query(
                    "INSERT INTO ai_chat_message (id, tenant_id, session_id, seq, role, content, workflow_yaml, dry_run_json, trace_id, created_at)
                     VALUES ($1,$2,$3,$4,'assistant',$5,$6,$7,$8,$9)",
                )
                .bind(&amsg_id_bg)
                .bind(&tenant_id)
                .bind(&sid_bg)
                .bind(assistant_seq)
                .bind(&content)
                .bind(&workflow_yaml)
                .bind(&dry_run_json)
                .bind(&trace_id_bg)
                .bind(&ts)
                .execute(&s_bg.db)
                .await;
                let _ = sqlx::query("UPDATE ai_chat_session SET updated_at = $1 WHERE id = $2")
                    .bind(&ts)
                    .bind(&sid_bg)
                    .execute(&s_bg.db)
                    .await;
                let _ = result_tx
                    .send(Ok(json!({
                        "message_id": amsg_id_bg,
                        "session_id": sid_bg,
                        "trace_id": trace_id_bg,
                        "content": content,
                        "reasoning": reasoning,
                        "workflow_yaml": workflow_yaml,
                        "workflow_summary": workflow_summary,
                        "dry_run": dry_run,
                    })))
                    .await;
                let _ = tx.send(StreamEvt::Done).await;
            }
            Err(err) => {
                let err_status = if err.contains("超时") || err.to_ascii_lowercase().contains("timeout") {
                    "timeout"
                } else {
                    "failure"
                };
                crate::call_logs::record_call(&s_bg, crate::call_logs::RecordCallInput {
                    tenant_id: tenant_id.clone(),
                    kind: "ai",
                    trace_id: trace_id_bg.clone(),
                    seq: 2,
                    direction: "outbound",
                    client: "FlowEditor AI".into(),
                    actor: actor_bg.clone(),
                    target: provider_label_bg.clone(),
                    action: "workflow.chat".into(),
                    model: model_label_bg.clone(),
                    transport: transport_name.into(),
                    status: err_status,
                    duration_ms: llm_dur_ms,
                    input_tokens: prompt_chars_est,
                    summary: err.clone(),
                    request_detail: req_meta,
                    response_detail: err.clone(),
                    ..Default::default()
                }).await;
                let _ = result_tx.send(Err(err.clone())).await;
                let _ = tx.send(StreamEvt::Error(err)).await;
            }
        }
    });

    let _guard = AbortOnDrop(join.abort_handle());
    let meta_payload = json!({
        "session_id": session_id,
        "title": session_title,
        "trace_id": trace_id,
        "provider_label": provider_label,
        "model": model_label,
        "user_message_id": user_msg_id,
        "assistant_message_id": assistant_msg_id,
    });

    let sse_stream = async_stream::stream! {
        let _keep_alive_guard = _guard;
        yield Ok::<Event, std::convert::Infallible>(Event::default().event("meta").data(meta_payload.to_string()));
        while let Some(evt) = rx.recv().await {
            match evt {
                StreamEvt::Reasoning(text) => {
                    yield Ok(Event::default().event("reasoning").data(json!({ "text": text }).to_string()));
                }
                StreamEvt::Delta(text) => {
                    yield Ok(Event::default().event("delta").data(json!({ "text": text }).to_string()));
                }
                StreamEvt::Done => {
                    if let Some(Ok(payload)) = result_rx.recv().await {
                        yield Ok(Event::default().event("done").data(payload.to_string()));
                    }
                    break;
                }
                StreamEvt::Error(err) => {
                    yield Ok(Event::default().event("error").data(json!({ "error": err }).to_string()));
                    break;
                }
            }
        }
    };

    let mut resp = Sse::new(sse_stream).keep_alive(KeepAlive::default()).into_response();
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp.headers_mut().insert(HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
    Ok(resp)
}

