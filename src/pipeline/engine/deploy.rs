use super::*;

// ───────────────────────── 部署 / 审批 / 回滚 ─────────────────────────

/// 服务重启后收敛被中断的部署：running/observing 标记失败（不触发自动回滚），queued 重新下发
pub async fn recover_interrupted_deployments(state: &Arc<AppState>) {
    let now = db::now_ts();
    if let Ok(rows) = sqlx::query(
        "UPDATE deployment SET status = 'failed', error = '服务重启，部署或观察期健康探测被中断', finished_at = $1 \
         WHERE status IN ('running', 'observing') RETURNING id, tenant_id",
    )
    .bind(&now)
    .fetch_all(&state.db)
    .await
    {
        if !rows.is_empty() {
            tracing::warn!("marked {} interrupted deployment(s) as failed after restart", rows.len());
            for r in &rows {
                let id = db::col_str(r, "id");
                let tid = db::col_str(r, "tenant_id");
                db::audit(
                    &state.db,
                    &tid,
                    "system",
                    "deployment.interrupted",
                    "deployment",
                    &id,
                    "failed",
                    "服务重启，部署或观察期健康探测被中断",
                )
                .await;
            }
        }
    }
    if let Ok(queued) = sqlx::query("SELECT id FROM deployment WHERE status = 'queued' ORDER BY created_at ASC")
        .fetch_all(&state.db)
        .await
    {
        for r in &queued {
            spawn_deployment(state.clone(), db::col_str(r, "id"));
        }
    }
}

pub fn spawn_deployment(state: Arc<AppState>, deployment_id: String) {
    tokio::spawn(async move {
        if let Err(e) = execute_deployment(state, deployment_id).await {
            tracing::error!("deployment failed: {e}");
        }
    });
}

async fn ensure_deploy_workdir(state: &Arc<AppState>, tenant_id: &str, workdir: &str, repo_url: &str, local_dir: &str, git_cred_id: &str, branch: &str, default_branch: &str) -> Result<(), String> {
    if Path::new(workdir).is_dir() && std::fs::read_dir(workdir).map(|mut i| i.next().is_some()).unwrap_or(false) { return Ok(()); }
    tokio::fs::create_dir_all(workdir).await.map_err(|e| e.to_string())?;
    if !repo_url.is_empty() {
        let b = if branch.is_empty() { default_branch } else { branch };
        let c = format!("git clone --depth 1 --branch {} -- {}", shell_quote(b), shell_quote(repo_url)) + &format!(" {}", shell_quote(workdir));
        let mut env = crate::git_auth::plain_git_env();
        let mut guard = None;
        if let Ok(tok) = decrypt_credential(state, tenant_id, git_cred_id).await {
            if let Ok(ap) = crate::git_auth::make_askpass(&tok) { env = ap.env.clone(); guard = Some(ap); }
        }
        let out = tokio::time::timeout(Duration::from_secs(180), Command::new(crate::shell::bash()).arg("-lc").arg(&c).envs(&env).stdin(std::process::Stdio::null()).output()).await.map_err(|_| "部署前拉取代码超时".to_string())?.map_err(|e| e.to_string())?;
        drop(guard);
        if !out.status.success() { return Err(format!("部署前重新拉取代码失败: {}", String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>())); }
    } else if !local_dir.is_empty() {
        let c = format!("rsync -a --exclude target --exclude node_modules {} {}/", shell_quote(&format!("{}/", local_dir.trim_end_matches('/'))), shell_quote(workdir));
        let out = tokio::time::timeout(Duration::from_secs(120), Command::new(crate::shell::bash()).arg("-lc").arg(&c).stdin(std::process::Stdio::null()).output()).await.map_err(|_| "部署前同步本地源码超时".to_string())?.map_err(|e| e.to_string())?;
        if !out.status.success() { return Err(format!("部署前同步本地源码失败: {}", String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>())); }
    } else {
        return Err("构建工作区已清理，且项目未配置源码地址，无法重新准备".into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObservePolicy {
    pub auto_rollback: bool,
    pub observe_secs: u64,
    pub observe_interval_secs: u64,
    pub observe_fail_threshold: u64,
}

pub(crate) fn parse_observe_policy(env_cfg: &Value) -> ObservePolicy {
    let auto_rollback = env_cfg
        .get("auto_rollback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let observe_secs = env_cfg
        .get("observe_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(600);
    let observe_interval_secs = env_cfg
        .get("observe_interval_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(5)
        .clamp(2, 60);
    let observe_fail_threshold = env_cfg
        .get("observe_fail_threshold")
        .and_then(|v| v.as_u64())
        .unwrap_or(2)
        .clamp(1, 10);
    ObservePolicy {
        auto_rollback,
        observe_secs,
        observe_interval_secs,
        observe_fail_threshold,
    }
}

async fn probe_deploy_health_once(
    ctx: &BCtx,
    health_steps: &[&Step],
    total_steps: usize,
    base_url: &str,
    deploy_services: &[String],
) -> (bool, i64, String) {
    let started = Instant::now();
    if !health_steps.is_empty() {
        let mut all_ok = true;
        let mut failed_name = String::new();
        for hs in health_steps {
            let code = run_step(ctx, hs, total_steps).await.unwrap_or(1);
            if code != 0 {
                all_ok = false;
                if failed_name.is_empty() {
                    failed_name = hs.name.clone();
                }
            }
        }
        let detail = if all_ok {
            format!("{} 个健康检查步骤通过", health_steps.len())
        } else {
            format!("步骤「{failed_name}」未通过")
        };
        (all_ok, started.elapsed().as_millis() as i64, detail)
    } else if !base_url.is_empty() {
        match ctx.state.http.get(base_url).timeout(Duration::from_secs(8)).send().await {
            Ok(r) => {
                let code = r.status().as_u16();
                let ok = r.status().is_success();
                (ok, started.elapsed().as_millis() as i64, format!("HTTP {code}"))
            }
            Err(e) => (
                false,
                started.elapsed().as_millis() as i64,
                format!("连接失败: {}", e.to_string().chars().take(120).collect::<String>()),
            ),
        }
    } else if !deploy_services.is_empty() && ctx.target_kind == "remote" {
        let code = do_health_check(ctx, "remote", deploy_services, None).await.unwrap_or(1);
        let ok = code == 0;
        (
            ok,
            started.elapsed().as_millis() as i64,
            if ok { "远端服务均 active".into() } else { "存在非 active 服务".into() },
        )
    } else {
        (true, 0, "无健康检查目标".into())
    }
}

pub async fn execute_deployment(state: Arc<AppState>, dep_id: String) -> Result<(), String> {
    let pre = sqlx::query("SELECT tenant_id, environment_id FROM deployment WHERE id = $1")
        .bind(&dep_id).fetch_one(&state.db).await.map_err(|e| format!("deployment not found: {e}"))?;
    let lock_tid = db::col_str(&pre, "tenant_id");
    let lock_eid = db::col_str(&pre, "environment_id");
    let env_lock = state.get_env_lock(&format!("{lock_tid}:{lock_eid}")).await;
    let _env_guard = env_lock.lock_owned().await;

    let row = sqlx::query("SELECT d.*, e.name AS env_name, e.env_type, e.config_json, p.steps_json, p.target_kind, p.target_server, b.workdir, b.pipeline_id, b.branch, pr.name AS project_name, pr.repo_url, pr.local_dir, pr.git_cred_id, pr.default_branch FROM deployment d JOIN environment e ON e.id = d.environment_id JOIN build b ON b.id = d.build_id JOIN pipeline p ON p.id = b.pipeline_id JOIN project pr ON pr.id = b.project_id WHERE d.id = $1")
        .bind(&dep_id).fetch_one(&state.db).await.map_err(|e| format!("deployment not found: {e}"))?;
    let get_s = |c: &str| db::col_str(&row, c);
    let tenant_id = get_s("tenant_id");
    let environment_id_s = get_s("environment_id");
    let env_name_s = get_s("env_name");
    let env_type_s = get_s("env_type");
    let project_name_s = get_s("project_name");
    let build_id_s = get_s("build_id");
    let strategy_s = get_s("strategy");
    let deployed_by_s = get_s("deployed_by");
    let rollback_of_s = get_s("rollback_of");
    let env_cfg: Value = serde_json::from_str(&get_s("config_json")).unwrap_or(json!({}));
    let policy = parse_observe_policy(&env_cfg);
    let target_kind = env_cfg.get("target_kind").and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| get_s("target_kind"));
    let target_server = env_cfg.get("target_server").and_then(|v| v.as_str()).map(str::to_string)
        .or_else(|| { let s = get_s("target_server"); if s.is_empty() { None } else { Some(s) } });
    let steps: Vec<Step> = serde_json::from_str(&get_s("steps_json")).unwrap_or_default();
    let workdir = get_s("workdir");
    let repo_url = get_s("repo_url");
    let local_dir = get_s("local_dir");
    let git_cred_id = get_s("git_cred_id");
    let branch = get_s("branch");
    let default_branch = get_s("default_branch");
    let base_url = env_cfg.get("base_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let deploy_services: Vec<String> = env_cfg.get("services").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();

    sqlx::query("UPDATE deployment SET status = $1, error = NULL WHERE id = $2").bind("running").bind(&dep_id).execute(&state.db).await.ok();

    let ctx = BCtx {
        state: state.clone(), tenant_id: tenant_id.clone(), build_id: format!("deploy-{dep_id}"), seq: Arc::new(AtomicI64::new(0)), secrets: Arc::new(vec![]),
        secret_keys: Arc::new(Default::default()),
        workdir: workdir.clone(), local_workdir: workdir.clone(), env: BTreeMap::new(), params: BTreeMap::new(),
        branch: if branch.is_empty() { default_branch.clone() } else { branch.clone() },
        cancel: Arc::new(AtomicBool::new(false)), target_kind, target_server, step_name: String::new(),
        resolved_agent_id: None, agent_os: None, agent_security_mode: None,
        run_id: String::new(),
    };

    let run: Result<Value, (String, Value)> = async {
        if ctx.target_kind != "remote" {
            ensure_deploy_workdir(&state, &tenant_id, &workdir, &repo_url, &local_dir, &git_cred_id, &branch, &default_branch)
                .await
                .map_err(|e| (e, json!({})))?;
        }
        let mut deploy_steps: Vec<&Step> = steps.iter().filter(|s| s.kind == "remote_action" || s.kind == "deploy").collect();
        if deploy_steps.is_empty() {
            deploy_steps = steps.iter().filter(|s| s.kind == "shell" && s.name.to_lowercase().contains("deploy")).collect();
        }
        if deploy_steps.is_empty() {
            return Err(("流水线中未定义部署步骤（kind=remote_action 或 deploy）".into(), json!({})));
        }

        for s in &deploy_steps {
            let code = run_step(&ctx, s, steps.len())
                .await
                .map_err(|e| (format!("部署步骤 {} 出错: {e}", s.name), json!({})))?;
            if code != 0 {
                return Err((format!("部署步骤 {} 失败 exit={code}", s.name), json!({})));
            }
        }

        let health_steps: Vec<&Step> = steps.iter().filter(|s| s.kind == "health_check").collect();
        let has_health_target = !health_steps.is_empty()
            || !base_url.is_empty()
            || (!deploy_services.is_empty() && ctx.target_kind == "remote");

        if has_health_target && policy.observe_secs > 0 {
            sqlx::query("UPDATE deployment SET status = 'observing' WHERE id = $1")
                .bind(&dep_id).execute(&state.db).await.ok();
            let mut samples: Vec<Value> = Vec::new();
            let mut fail_count = 0u64;
            let mut seq = 0u64;
            let deadline = Instant::now() + Duration::from_secs(policy.observe_secs);
            loop {
                seq += 1;
                let (sample_ok, latency_ms, detail) = probe_deploy_health_once(
                    &ctx, &health_steps, steps.len(), &base_url, &deploy_services,
                ).await;
                if !sample_ok {
                    fail_count += 1;
                }
                samples.push(json!({
                    "seq": seq,
                    "at": db::now_ts(),
                    "ok": sample_ok,
                    "latency_ms": latency_ms,
                    "detail": detail,
                }));
                let health_obj = json!({
                    "health_url": if base_url.is_empty() { Value::Null } else { Value::String(base_url.clone()) },
                    "services": deploy_services,
                    "observe_secs": policy.observe_secs,
                    "observe_interval_secs": policy.observe_interval_secs,
                    "observe_fail_threshold": policy.observe_fail_threshold,
                    "fail_count": fail_count,
                    "ok": fail_count < policy.observe_fail_threshold,
                    "samples": samples,
                });
                let live_hj = serde_json::to_string(&health_obj).unwrap_or_else(|_| "{}".into());
                sqlx::query("UPDATE deployment SET health_json = $1 WHERE id = $2")
                    .bind(&live_hj).bind(&dep_id).execute(&state.db).await.ok();

                if fail_count >= policy.observe_fail_threshold {
                    return Err((
                        format!("部署观察期健康检查失败（累计失败 {fail_count} 次，达到阈值 {}）", policy.observe_fail_threshold),
                        health_obj,
                    ));
                }
                let now = Instant::now();
                if now >= deadline {
                    return Ok(health_obj);
                }
                let sleep_for = Duration::from_secs(policy.observe_interval_secs).min(deadline - now);
                tokio::time::sleep(sleep_for).await;
            }
        }

        let mut health_obj = json!({});
        let mut healthy = true;
        if !health_steps.is_empty() {
            let n_h = health_steps.len();
            for hs in &health_steps {
                let code = run_step(&ctx, hs, steps.len()).await.unwrap_or(1);
                if code != 0 { healthy = false; }
            }
            health_obj = json!({ "steps_checked": n_h, "ok": healthy });
        } else if !base_url.is_empty() {
            let code = do_health_check(&ctx, "local", &[], Some(base_url.clone())).await.unwrap_or(1);
            health_obj = json!({ "health_url": base_url, "ok": code == 0 });
            if code != 0 { healthy = false; }
        } else if !deploy_services.is_empty() && ctx.target_kind == "remote" {
            let code = do_health_check(&ctx, "remote", &deploy_services, None).await.unwrap_or(1);
            health_obj = json!({ "services": deploy_services, "ok": code == 0 });
            if code != 0 { healthy = false; }
        }

        if healthy { Ok(health_obj) } else { Err(("部署后健康检查未通过".into(), health_obj)) }
    }.await;

    let ok = run.is_ok();
    let (err, mut health_val) = match run {
        Ok(h) => (None, h),
        Err((e, h)) => (Some(e), h),
    };
    let health_json = serde_json::to_string(&health_val).unwrap_or_else(|_| "{}".into());
    sqlx::query("UPDATE deployment SET status = $1, error = $2, health_json = $3, finished_at = $4 WHERE id = $5")
        .bind(if ok { "succeeded" } else { "failed" }).bind(&err).bind(&health_json).bind(db::now_ts()).bind(&dep_id)
        .execute(&state.db).await.ok();
    db::audit(&state.db, &tenant_id, "system", "deployment.finish", "deployment", &dep_id, if ok { "ok" } else { "failed" }, &err.clone().unwrap_or_else(|| "ok".into())).await;

    // 关键：在触发通知或自动回滚前释放环境互斥锁，避免回滚任务获取 env_lock 死锁
    drop(_env_guard);

    let dep_payload = json!({
        "deployment_id": dep_id,
        "build_id": build_id_s,
        "project_name": project_name_s,
        "env_name": env_name_s,
        "env_type": env_type_s,
        "strategy": strategy_s,
        "deployed_by": deployed_by_s,
        "branch": branch,
        "error": err,
    });
    if ok {
        fire_alerts(&state, &tenant_id, "deployment.succeeded", &dep_payload).await;
    } else {
        fire_alerts(&state, &tenant_id, "deployment.failed", &dep_payload).await;
        if policy.auto_rollback
            && rollback_of_s.is_empty()
            && strategy_s != "rollback"
            && strategy_s != "auto_rollback"
        {
            let prev = sqlx::query(
                "SELECT build_id FROM deployment WHERE environment_id = $1 AND tenant_id = $2 \
                 AND status = 'succeeded' AND build_id != $3 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(&environment_id_s)
            .bind(&tenant_id)
            .bind(&build_id_s)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
            if let Some(prev_row) = prev {
                let prev_build = db::col_str(&prev_row, "build_id");
                if let Ok(rb_dep_id) = create_and_dispatch_deployment(
                    &state,
                    &tenant_id,
                    &prev_build,
                    &environment_id_s,
                    "auto_rollback",
                    "system:auto_rollback",
                    "admin",
                    Some(&dep_id),
                    false,
                ).await {
                    if let Some(obj) = health_val.as_object_mut() {
                        obj.insert("auto_rollback_deployment_id".into(), Value::String(rb_dep_id.clone()));
                        obj.insert("auto_rollback_to_build".into(), Value::String(prev_build.clone()));
                    }
                    let updated_hj = serde_json::to_string(&health_val).unwrap_or_else(|_| "{}".into());
                    sqlx::query("UPDATE deployment SET health_json = $1 WHERE id = $2")
                        .bind(&updated_hj).bind(&dep_id).execute(&state.db).await.ok();
                    db::audit(
                        &state.db,
                        &tenant_id,
                        "system:auto_rollback",
                        "deployment.auto_rollback",
                        "deployment",
                        &rb_dep_id,
                        "ok",
                        &format!("failed={dep_id} -> build={prev_build}"),
                    ).await;
                    let rb_payload = json!({
                        "deployment_id": dep_id,
                        "build_id": build_id_s,
                        "rollback_deployment_id": rb_dep_id,
                        "rollback_to_build": prev_build,
                        "project_name": project_name_s,
                        "env_name": env_name_s,
                        "env_type": env_type_s,
                        "strategy": "auto_rollback",
                        "deployed_by": "system:auto_rollback",
                        "branch": branch,
                        "error": err,
                    });
                    fire_alerts(&state, &tenant_id, "deployment.auto_rollback", &rb_payload).await;
                }
            }
        }
    }
    Ok(())
}

pub async fn create_and_dispatch_deployment(
    state: &Arc<AppState>, tenant_id: &str, build_id: &str, environment_id: &str,
    strategy: &str, deployed_by: &str, role: &str, rollback_of: Option<&str>, force_approval: bool,
) -> Result<String, String> {
    let env_row = sqlx::query("SELECT * FROM environment WHERE id = $1 AND tenant_id = $2").bind(environment_id).bind(tenant_id)
        .fetch_optional(&state.db).await.map_err(|e| e.to_string())?.ok_or("环境不存在")?;
    let env_type = db::col_str(&env_row, "env_type");
    let env_cfg: Value = serde_json::from_str(&db::col_str(&env_row, "config_json")).unwrap_or(json!({}));
    let project_id = db::col_str(&env_row, "project_id");
    let cfg_approval = env_cfg.get("require_approval").and_then(|v| v.as_bool()).unwrap_or(false);
    let need_approval = strategy != "auto_rollback"
        && (force_approval || cfg_approval || (env_type != "test" && role != "admin"));

    let dep_id = db::new_id();
    let status = if need_approval { "awaiting_approval" } else { "queued" };
    sqlx::query("INSERT INTO deployment (id, tenant_id, project_id, build_id, environment_id, status, strategy, rollback_of, deployed_by, health_json, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, '{}', $10)")
        .bind(&dep_id).bind(tenant_id).bind(&project_id).bind(build_id).bind(environment_id).bind(status)
        .bind(strategy).bind(rollback_of).bind(deployed_by).bind(db::now_ts()).execute(&state.db).await.map_err(|e| e.to_string())?;
    if need_approval {
        db::audit(&state.db, tenant_id, deployed_by, "deployment.await_approval", "deployment", &dep_id, "ok", &format!("env_type={env_type}")).await;
        let st_clone = state.clone();
        let tid = tenant_id.to_string();
        let dep_id_s = dep_id.clone();
        let bid = build_id.to_string();
        let env_name = db::col_str(&env_row, "name");
        let env_t = env_type.clone();
        let strat = strategy.to_string();
        let who = deployed_by.to_string();
        tokio::spawn(async move {
            let meta = sqlx::query(
                "SELECT b.branch, \
                        COALESCE(NULLIF(b.project_name_snap, ''), pr.name, '') AS project_name \
                 FROM build b LEFT JOIN project pr ON pr.id = b.project_id WHERE b.id = $1",
            )
            .bind(&bid).fetch_optional(&st_clone.db).await.ok().flatten();
            let (branch, project_name) = if let Some(m) = meta {
                (db::col_str(&m, "branch"), db::col_str(&m, "project_name"))
            } else {
                Default::default()
            };
            let payload = json!({
                "approval_kind": "环境部署审批",
                "project_name": project_name,
                "env_name": env_name,
                "env_type": env_t,
                "strategy": strat,
                "branch": branch,
                "deployed_by": who,
                "approvers": "管理员",
                "deployment_id": dep_id_s,
                "build_id": bid,
            });
            fire_alerts(&st_clone, &tid, "approval.pending", &payload).await;
        });
    } else {
        spawn_deployment(state.clone(), dep_id.clone());
    }
    Ok(dep_id)
}

pub async fn dispatch_alert_test(state: &Arc<AppState>, tenant_id: &str, rule_id: &str) -> Result<String, String> {
    let row = sqlx::query("SELECT * FROM alert_rule WHERE id = $1 AND tenant_id = $2").bind(rule_id).bind(tenant_id)
        .fetch_optional(&state.db).await.map_err(|e| e.to_string())?.ok_or("告警规则不存在")?;
    deliver_alert(state, tenant_id, &row, "alert.test", &json!({
        "project_name": "KunAIFlow",
        "pipeline_name": "通知通道连通性测试",
        "branch": "main",
        "trigger_by": "admin",
        "message": "这是一条来自 KunAIFlow 的测试通知卡片"
    })).await
}

async fn deliver_alert(state: &Arc<AppState>, tenant_id: &str, rule: &sqlx::postgres::PgRow, event: &str, payload: &Value) -> Result<String, String> {
    let channel = db::col_str(rule, "channel");
    let target = db::col_str(rule, "target");
    let rule_id = db::col_str(rule, "id");
    let secret_ct = db::col_str(rule, "secret_ciphertext");
    let secret = if !secret_ct.is_empty() {
        crypto::open(&state.key, &secret_ct).unwrap_or_default()
    } else {
        String::new()
    };
    let (status, detail) = if channel == "email" {
        match crate::notify::load_smtp_config(state, tenant_id).await {
            Some(smtp_cfg) => crate::notify::send_email_notification(&smtp_cfg, &target, event, payload, true).await,
            None => ("failed".to_string(), "尚未配置邮件 SMTP 服务器，请先在「审计与告警」配置 SMTP".to_string()),
        }
    } else {
        crate::notify::send_notification(
            &state.http, &channel, &target, &secret, tenant_id, event, payload,
        ).await
    };
    sqlx::query("INSERT INTO alert_delivery (id, tenant_id, rule_id, event, channel, status, detail, ts) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(db::new_id()).bind(tenant_id).bind(&rule_id).bind(event).bind(&channel).bind(&status).bind(&detail).bind(db::now_ts())
        .execute(&state.db).await.ok();
    if status == "sent" { Ok(detail) } else { Err(detail) }
}

pub async fn fire_alerts(state: &Arc<AppState>, tenant_id: &str, event: &str, payload: &Value) {
    let Ok(rules) = sqlx::query("SELECT * FROM alert_rule WHERE tenant_id = $1 AND enabled = 1").bind(tenant_id).fetch_all(&state.db).await else { return; };
    for r in rules {
        let re = db::col_str(&r, "event");
        let matched = re == "*" || re == event || (re.ends_with('*') && event.starts_with(re.trim_end_matches('*')));
        if matched { let _ = deliver_alert(state, tenant_id, &r, event, payload).await; }
    }
}

