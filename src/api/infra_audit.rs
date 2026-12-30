use super::*;

// ─────────────── 目标机与环境探测 ───────────────

pub(super) async fn list_targets(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let force = q.get("refresh").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false);
    let local_toolchains = crate::toolchain::detect_installs_cached(&s, &auth.tenant_id, force).await;
    let pick_raw = |tool: &str| -> String {
        local_toolchains.iter()
            .find(|i| i.tool == tool && i.version != "?" && i.default)
            .or_else(|| local_toolchains.iter().find(|i| i.tool == tool && i.version != "?"))
            .map(|i| if !i.raw.is_empty() { i.raw.clone() } else { i.version.clone() })
            .unwrap_or_default()
    };
    let local_probe = json!({
        "java": pick_raw("java"),
        "node": pick_raw("node"),
        "maven": pick_raw("maven"),
        "rust": pick_raw("rust"),
        "go": pick_raw("go"),
    });
    let has_pwsh = crate::shell::find_in_path("pwsh").is_some();
    Ok(Json(json!({
        "local_probe": local_probe,
        "local_toolchains": local_toolchains,
        "server_os": std::env::consts::OS,
        "has_pwsh": has_pwsh
    })))
}

#[derive(Deserialize)]
pub(super) struct ToolchainInstallReq { tool: String, path: String, server_id: Option<String> }

pub(super) async fn add_toolchain_install(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ToolchainInstallReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let tool = req.tool.trim().to_string();
    let path = req.path.trim().to_string();
    let server_id = req.server_id.unwrap_or_default().trim().to_string();
    if path.is_empty() { return Err(AppError::bad("请填写路径")); }
    let (bin_name, version_args, is_builtin) = if crate::toolchain::TOOLS.contains(&tool.as_str()) {
        (crate::toolchain::bin_name(&tool).to_string(), String::new(), true)
    } else {
        let ct = crate::toolchain::load_custom_types(&s, &auth.tenant_id).await.into_iter().find(|t| t.key == tool)
            .ok_or_else(|| AppError::bad("不支持的工具类型"))?;
        (ct.bin, ct.version_args, false)
    };
    if !server_id.is_empty() {
        // 服务器或探针节点上的自定义路径：不能用本机文件系统校验，改为插入后通过 SSH 或探针探测验证
        let srv_ok = sqlx::query("SELECT id FROM server WHERE id = $1 AND tenant_id = $2")
            .bind(&server_id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.is_some();
        let agent_ok = if srv_ok {
            false
        } else {
            sqlx::query("SELECT id FROM agent WHERE id = $1 AND tenant_id = $2")
                .bind(&server_id).bind(&auth.tenant_id).fetch_optional(&s.db).await?.is_some()
        };
        if !srv_ok && !agent_ok { return Err(AppError::bad("服务器或探针不存在或不属于当前团队")); }
        if agent_ok && !s.agents.is_online(&server_id).await {
            return Err(AppError::bad("探针当前离线，无法校验自定义路径"));
        }
        let id = db::new_id();
        sqlx::query("INSERT INTO toolchain_install (id, tenant_id, tool, path, server_id, created_at) VALUES ($1,$2,$3,$4,$5,$6)")
            .bind(&id).bind(&auth.tenant_id).bind(&tool).bind(&path).bind(&server_id).bind(db::now_ts()).execute(&s.db).await?;
        if agent_ok {
            let list = match crate::agent::probe_agent_toolchains(&s, &auth.tenant_id, &server_id).await {
                Ok(l) => l,
                Err(e) => {
                    sqlx::query("DELETE FROM toolchain_install WHERE id = $1").bind(&id).execute(&s.db).await.ok();
                    return Err(AppError::bad(format!("探针探测失败: {e}")));
                }
            };
            if let Some(inst) = list.iter().find(|i| i.id.as_deref() == Some(id.as_str()) && i.version != "?") {
                db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.install.add", "toolchain_install", &id, "ok", &format!("{tool} {path} agent={server_id}")).await;
                return Ok(Json(json!({ "id": id, "tool": tool, "version": inst.version, "raw": inst.raw, "path": inst.path, "source": "custom" })));
            }
            let detail_err = list.iter()
                .find(|i| i.id.as_deref() == Some(id.as_str()))
                .map(|i| i.raw.trim())
                .filter(|r| !r.is_empty() && *r != "路径不可用")
                .map(|r| format!("探针无法识别该路径版本：{r}（可填可执行文件本身或安装目录）"))
                .unwrap_or_else(|| "探针该路径下未找到可执行文件或无法识别版本（可填可执行文件本身或安装目录）".to_string());
            sqlx::query("DELETE FROM toolchain_install WHERE id = $1").bind(&id).execute(&s.db).await.ok();
            crate::agent::trigger_agent_probe_best_effort(&s, &auth.tenant_id, &server_id).await;
            return Err(AppError::bad(detail_err));
        }
        let list = match crate::toolchain::detect_remote_installs(&s, &auth.tenant_id, &server_id).await {
            Ok(l) => l,
            Err(e) => {
                sqlx::query("DELETE FROM toolchain_install WHERE id = $1").bind(&id).execute(&s.db).await.ok();
                return Err(AppError::bad(format!("服务器探测失败: {e}")));
            }
        };
        if let Some(inst) = list.iter().find(|i| i.id.as_deref() == Some(id.as_str())) {
            db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.install.add", "toolchain_install", &id, "ok", &format!("{tool} {path} server={server_id}")).await;
            return Ok(Json(json!({ "id": id, "tool": tool, "version": inst.version, "raw": inst.raw, "path": inst.path, "source": "custom" })));
        }
        sqlx::query("DELETE FROM toolchain_install WHERE id = $1").bind(&id).execute(&s.db).await.ok();
        return Err(AppError::bad("该路径下未找到可执行文件或无法识别版本（可填可执行文件本身或安装目录）"));
    }
    let bin = crate::toolchain::resolve_custom_bin(&bin_name, &path).ok_or_else(|| AppError::bad("该路径下未找到可执行文件（可填可执行文件本身或安装目录）"))?;
    let fallback_jh = crate::toolchain::detect_local_java_home(&s, &auth.tenant_id).await;
    let probed = if is_builtin {
        crate::toolchain::probe_bin_with_java(&bin, &tool, fallback_jh.as_deref()).await
    } else {
        crate::toolchain::probe_custom_bin_with_java(&bin, &version_args, fallback_jh.as_deref()).await
    };
    let (version, raw) = probed.ok_or_else(|| AppError::bad("无法识别该路径的工具版本"))?;
    let id = db::new_id();
    sqlx::query("INSERT INTO toolchain_install (id, tenant_id, tool, path, created_at) VALUES ($1,$2,$3,$4,$5)")
        .bind(&id).bind(&auth.tenant_id).bind(&tool).bind(&path).bind(db::now_ts()).execute(&s.db).await?;
    crate::toolchain::invalidate_local_cache(&s, &auth.tenant_id).await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.install.add", "toolchain_install", &id, "ok", &format!("{tool} {path}")).await;
    Ok(Json(json!({ "id": id, "tool": tool, "version": version, "raw": raw, "path": bin.display().to_string(), "source": "custom" })))
}

pub(super) async fn delete_toolchain_install(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT server_id FROM toolchain_install WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("自定义路径不存在"))?;
    let server_id = db::col_str(&row, "server_id");
    sqlx::query("DELETE FROM toolchain_install WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if !server_id.is_empty() && s.agents.is_online(&server_id).await {
        crate::agent::trigger_agent_probe_best_effort(&s, &auth.tenant_id, &server_id).await;
    } else if server_id.is_empty() {
        crate::toolchain::invalidate_local_cache(&s, &auth.tenant_id).await;
    }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.install.delete", "toolchain_install", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct ToolchainTypeReq { key: String, label: String, bin: String, version_args: Option<String> }

pub(super) fn valid_toolchain_key(k: &str) -> bool {
    let mut cs = k.chars();
    match cs.next() { Some(c) if c.is_ascii_lowercase() => {}, _ => return false }
    k.len() <= 24 && k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub(super) async fn list_toolchain_types(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let ts = crate::toolchain::load_custom_types(&s, &auth.tenant_id).await;
    Ok(Json(serde_json::to_value(ts).unwrap_or(json!([]))))
}

pub(super) async fn create_toolchain_type(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ToolchainTypeReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let key = req.key.trim().to_lowercase();
    let label = req.label.trim().to_string();
    let bin = req.bin.trim().to_string();
    if !valid_toolchain_key(&key) { return Err(AppError::bad("插件标识需以小写字母开头，仅含小写字母/数字/下划线，最长 24 位")); }
    if ["jdk", "maven", "node", "rust", "go", "java"].contains(&key.as_str()) { return Err(AppError::bad("该标识为内置插件保留")); }
    if label.is_empty() || bin.is_empty() { return Err(AppError::bad("请填写名称和可执行文件名")); }
    if sqlx::query("SELECT id FROM toolchain_type WHERE tenant_id = $1 AND key = $2").bind(&auth.tenant_id).bind(&key).fetch_optional(&s.db).await?.is_some() {
        return Err(AppError::bad("插件标识已存在"));
    }
    let version_args = req.version_args.unwrap_or_default().trim().to_string();
    let version_args = if version_args.is_empty() { "--version".to_string() } else { version_args };
    let id = db::new_id();
    sqlx::query("INSERT INTO toolchain_type (id, tenant_id, key, label, bin, version_args, created_at) VALUES ($1,$2,$3,$4,$5,$6,$7)")
        .bind(&id).bind(&auth.tenant_id).bind(&key).bind(&label).bind(&bin).bind(&version_args).bind(db::now_ts()).execute(&s.db).await?;
    crate::toolchain::invalidate_local_cache(&s, &auth.tenant_id).await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.type.create", "toolchain_type", &id, "ok", &format!("{key} {bin}")).await;
    Ok(Json(json!({ "id": id })))
}

pub(super) async fn delete_toolchain_type(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT key FROM toolchain_type WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("自定义插件不存在"))?;
    let key = db::col_str(&row, "key");
    sqlx::query("DELETE FROM toolchain_type WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    sqlx::query("DELETE FROM toolchain_install WHERE tenant_id = $1 AND tool = $2").bind(&auth.tenant_id).bind(&key).execute(&s.db).await?;
    crate::toolchain::invalidate_local_cache(&s, &auth.tenant_id).await;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "toolchain.type.delete", "toolchain_type", &id, "ok", &key).await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct CheckTargetReq { server: String, services: Option<Vec<String>> }
pub(super) async fn check_target(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<CheckTargetReq>) -> ApiResult<Json<Value>> {
    let sid = s.mcp.resolve_server(&req.server).await.map_err(AppError::bad)?;
    let mut args = json!({ "serverId": sid });
    if let Some(svcs) = req.services { args["services"] = json!(svcs); }
    let v = s.mcp.call_tool("check_server", args, 30).await.map_err(AppError::bad)?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "target.check", "target", &req.server, "ok", "").await;
    Ok(Json(v))
}

// ─────────────── 凭据（加密，只写不回显） ───────────────

pub(super) async fn list_credentials(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT id, name, kind, project_id, updated_at FROM credential WHERE tenant_id = $1 ORDER BY updated_at DESC").bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "kind": db::col_str(r, "kind"),
        "project_id": db::col_opt(r, "project_id"), "scope": db::col_opt(r, "project_id").unwrap_or_else(|| "全团队".into()),
        "updated_at": db::col_str(r, "updated_at"), "hint": "••••••"
    })).collect())))
}

#[derive(Deserialize)]
pub(super) struct CredReq { name: String, kind: Option<String>, project_id: Option<String>, value: String }
pub(super) async fn create_credential(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<CredReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if req.value.is_empty() { return Err(AppError::bad("密文值不能为空")); }
    if req.value.len() > 8192 { return Err(AppError::bad("凭据过长")); }
    let ct = crypto::seal(&s.key, &req.value).map_err(AppError::internal)?;
    let id = db::new_id();
    sqlx::query("INSERT INTO credential (id, tenant_id, project_id, name, kind, ciphertext, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.project_id).bind(&req.name).bind(req.kind.unwrap_or_else(|| "secret".into())).bind(ct).bind(db::now_ts())
        .execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "credential.create", "credential", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id })))
}

pub(super) async fn delete_credential(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    sqlx::query("DELETE FROM credential WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "credential.delete", "credential", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

// ─────────────── 告警规则与投递 ───────────────

pub(super) async fn list_alert_rules(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT * FROM alert_rule WHERE tenant_id = $1 ORDER BY created_at DESC").bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "event": db::col_str(r, "event"),
        "channel": db::col_str(r, "channel"), "target": db::col_str(r, "target"),
        "has_secret": !db::col_str(r, "secret_ciphertext").is_empty(),
        "enabled": db::col_i64(r, "enabled") != 0
    })).collect())))
}

#[derive(Deserialize)]
pub(super) struct AlertRuleReq {
    name: String, event: String, channel: String, target: String, enabled: Option<bool>,
    secret: Option<String>, clear_secret: Option<bool>,
}
pub(super) fn validate_alert_channel(ch: &str) -> Result<String, AppError> {
    match ch.trim() {
        "webhook" | "feishu" | "dingtalk" | "wecom" | "email" => Ok(ch.trim().to_string()),
        other => Err(AppError::bad(format!("不支持的通知通道: {other}（支持 webhook / feishu / dingtalk / wecom / email）"))),
    }
}
pub(super) async fn create_alert_rule(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<AlertRuleReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let channel = validate_alert_channel(&req.channel)?;
    if channel == "email" {
        crate::notify::parse_recipients(&req.target).map_err(AppError::bad)?;
    }
    let secret_ct = if let Some(sec) = req.secret.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        crypto::seal(&s.key, sec).map_err(AppError::internal)?
    } else {
        String::new()
    };
    let id = db::new_id();
    sqlx::query("INSERT INTO alert_rule (id, tenant_id, name, event, channel, target, enabled, secret_ciphertext, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
        .bind(&id).bind(&auth.tenant_id).bind(&req.name).bind(&req.event).bind(&channel).bind(&req.target)
        .bind(if req.enabled.unwrap_or(true) { 1 } else { 0 }).bind(&secret_ct).bind(db::now_ts()).execute(&s.db).await?;
    Ok(Json(json!({ "id": id })))
}

pub(super) async fn update_alert_rule(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<AlertRuleReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let channel = validate_alert_channel(&req.channel)?;
    if channel == "email" {
        crate::notify::parse_recipients(&req.target).map_err(AppError::bad)?;
    }
    sqlx::query("UPDATE alert_rule SET name = $1, event = $2, channel = $3, target = $4, enabled = $5 WHERE id = $6 AND tenant_id = $7")
        .bind(&req.name).bind(&req.event).bind(&channel).bind(&req.target).bind(if req.enabled.unwrap_or(true) { 1 } else { 0 })
        .bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if req.clear_secret.unwrap_or(false) {
        sqlx::query("UPDATE alert_rule SET secret_ciphertext = '' WHERE id = $1 AND tenant_id = $2")
            .bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    } else if let Some(sec) = req.secret.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        let ct = crypto::seal(&s.key, sec).map_err(AppError::internal)?;
        sqlx::query("UPDATE alert_rule SET secret_ciphertext = $1 WHERE id = $2 AND tenant_id = $3")
            .bind(&ct).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    }
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn delete_alert_rule(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    sqlx::query("DELETE FROM alert_rule WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn test_alert_rule(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    engine::dispatch_alert_test(&s, &auth.tenant_id, &id).await.map(|msg| Json(json!({ "ok": true, "detail": msg }))).map_err(AppError::bad)
}

pub(super) async fn list_alert_deliveries(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT * FROM alert_delivery WHERE tenant_id = $1 ORDER BY ts DESC LIMIT 100").bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "event": db::col_str(r, "event"), "channel": db::col_str(r, "channel"),
        "status": db::col_str(r, "status"), "detail": db::col_str(r, "detail"), "ts": db::col_str(r, "ts")
    })).collect())))
}

// ─────────────── 审计 ───────────────

pub(super) async fn query_audit_rows(s: &Arc<AppState>, tenant_id: &str, q: &HashMap<String, String>, limit: i64) -> ApiResult<Vec<sqlx::postgres::PgRow>> {
    let mut sql = "SELECT * FROM audit_log WHERE tenant_id = $1".to_string();
    let mut binds: Vec<String> = vec![tenant_id.to_string()];
    let mut pos = 2;
    if let Some(a) = q.get("actor").filter(|s| !s.is_empty()) { sql.push_str(&format!(" AND actor LIKE ${pos}")); binds.push(format!("%{a}%")); pos += 1; }
    if let Some(a) = q.get("action").filter(|s| !s.is_empty()) { sql.push_str(&format!(" AND action LIKE ${pos}")); binds.push(format!("%{a}%")); pos += 1; }
    if let Some(r) = q.get("result").filter(|s| !s.is_empty()) { sql.push_str(&format!(" AND result = ${pos}")); binds.push(r.clone()); }
    sql.push_str(&format!(" ORDER BY ts DESC LIMIT {}", limit.min(5000).max(1)));
    let mut query = sqlx::query(&sql);
    for b in binds { query = query.bind(b); }
    Ok(query.fetch_all(&s.db).await?)
}

pub(super) fn audit_item(r: &sqlx::postgres::PgRow) -> Value {
    let ts = db::col_str(r, "ts");
    json!({
        "id": db::col_str(r, "id"), "ts": ts, "actor": db::col_str(r, "actor"), "action": db::col_str(r, "action"),
        "target_type": db::col_str(r, "target_type"), "target_id": db::col_str(r, "target_id"),
        "target": format!("{} {}", db::col_str(r, "target_type"), db::col_str(r, "target_id")),
        "result": db::col_str(r, "result"), "detail": db::col_str(r, "detail")
    })
}

pub(super) async fn list_audit(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let rows = query_audit_rows(&s, &auth.tenant_id, &q, 500).await?;
    Ok(Json(Value::Array(rows.iter().map(audit_item).collect())))
}

pub(super) async fn export_audit(State(s): State<Arc<AppState>>, auth: Auth, Query(q): Query<HashMap<String, String>>) -> ApiResult<Response> {
    auth.require("admin")?;
    let rows = query_audit_rows(&s, &auth.tenant_id, &q, 5000).await?;
    let esc = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let mut csv = String::from("\u{feff}ts,actor,action,target_type,target_id,result,detail\n");
    for r in &rows {
        csv.push_str(&format!("{},{},{},{},{},{},{}\n",
            esc(&db::col_str(r, "ts")), esc(&db::col_str(r, "actor")), esc(&db::col_str(r, "action")),
            esc(&db::col_str(r, "target_type")), esc(&db::col_str(r, "target_id")), esc(&db::col_str(r, "result")), esc(&db::col_str(r, "detail"))));
    }
    Ok(Response::builder().header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(header::CONTENT_DISPOSITION, "attachment; filename=\"audit.csv\"").body(Body::from(csv)).unwrap())
}


// ─────────────── 服务器管理（SFTP / FTP 上传目标） ───────────────

#[derive(Deserialize)]
pub(super) struct ServerReq {
    name: String,
    protocol: String,
    host: String,
    port: Option<i64>,
    username: String,
    password: Option<String>,
    remote_dir: Option<String>,
}

pub(super) fn normalize_server(req: &ServerReq) -> Result<(String, i64, String), AppError> {
    if req.name.trim().is_empty() || req.host.trim().is_empty() || req.username.trim().is_empty() {
        return Err(AppError::bad("名称、主机和用户名不能为空"));
    }
    let protocol = req.protocol.trim().to_lowercase();
    if !["sftp", "ftp", "ssh"].contains(&protocol.as_str()) { return Err(AppError::bad("协议仅支持 sftp / ftp / ssh")); }
    let port = req.port.unwrap_or(if protocol == "sftp" || protocol == "ssh" { 22 } else { 21 });
    if port < 1 || port > 65535 { return Err(AppError::bad("端口不合法")); }
    Ok((protocol, port, req.remote_dir.clone().unwrap_or_default().trim().to_string()))
}

pub(super) fn server_row_json(r: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "name"),
        "protocol": db::col_str(r, "protocol"), "host": db::col_str(r, "host"),
        "port": db::col_i64(r, "port"), "username": db::col_str(r, "username"),
        "remote_dir": db::col_str(r, "remote_dir"), "created_at": db::col_str(r, "created_at"),
        "has_password": r.get::<bool, _>("has_password")
    })
}

pub(super) async fn list_servers(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT id, name, protocol, host, port, username, remote_dir, created_at, (password_ciphertext <> '') AS has_password FROM server WHERE tenant_id = $1 ORDER BY created_at DESC")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(server_row_json).collect())))
}

pub(super) async fn create_server(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ServerReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let (protocol, port, remote_dir) = normalize_server(&req)?;
    let pw = req.password.as_deref().unwrap_or("").trim();
    if pw.is_empty() { return Err(AppError::bad("请填写登录密码（加密存储，不回显）")); }
    let ct = crypto::seal(&s.key, pw).map_err(AppError::bad)?;
    let id = db::new_id();
    sqlx::query("INSERT INTO server (id, tenant_id, name, protocol, host, port, username, password_ciphertext, remote_dir, created_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
        .bind(&id).bind(&auth.tenant_id).bind(req.name.trim()).bind(&protocol).bind(req.host.trim())
        .bind(port).bind(req.username.trim()).bind(ct).bind(&remote_dir).bind(db::now_ts())
        .execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "server.create", "server", &id, "ok", &req.name).await;
    Ok(Json(json!({ "id": id })))
}

pub(super) async fn update_server(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>, Json(req): Json<ServerReq>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let (protocol, port, remote_dir) = normalize_server(&req)?;
    let old = sqlx::query("SELECT password_ciphertext FROM server WHERE id = $1 AND tenant_id = $2")
        .bind(&id).bind(&auth.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::not_found("服务器不存在"))?;
    let pw = req.password.as_deref().unwrap_or("").trim();
    let ct = if pw.is_empty() { db::col_str(&old, "password_ciphertext") } else { crypto::seal(&s.key, pw).map_err(AppError::bad)? };
    let r = sqlx::query("UPDATE server SET name=$1, protocol=$2, host=$3, port=$4, username=$5, password_ciphertext=$6, remote_dir=$7 WHERE id=$8 AND tenant_id=$9")
        .bind(req.name.trim()).bind(&protocol).bind(req.host.trim()).bind(port).bind(req.username.trim())
        .bind(ct).bind(&remote_dir).bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if r.rows_affected() == 0 { return Err(AppError::not_found("服务器不存在")); }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "server.update", "server", &id, "ok", &req.name).await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn delete_server(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let r = sqlx::query("DELETE FROM server WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id).execute(&s.db).await?;
    if r.rows_affected() == 0 { return Err(AppError::not_found("服务器不存在")); }
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "server.delete", "server", &id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn server_toolchains(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT protocol FROM server WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("服务器不存在"))?;
    let protocol = db::col_str(&row, "protocol");
    if protocol != "sftp" && protocol != "ssh" { return Err(AppError::bad("仅 SSH / SFTP 服务器支持插件探测")); }
    let list = crate::toolchain::detect_remote_installs(&s, &auth.tenant_id, &id).await.map_err(AppError::bad)?;
    Ok(Json(json!({ "installs": list })))
}

pub(super) async fn test_server(State(s): State<Arc<AppState>>, auth: Auth, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("member")?;
    let row = sqlx::query("SELECT protocol, host, port, username FROM server WHERE id = $1 AND tenant_id = $2").bind(&id).bind(&auth.tenant_id)
        .fetch_optional(&s.db).await?.ok_or_else(|| AppError::not_found("服务器不存在"))?;
    let proto = db::col_str(&row, "protocol");
    if proto == "ssh" || proto == "sftp" {
        let user = db::col_str(&row, "username");
        let host = db::col_str(&row, "host");
        let port = db::col_i64(&row, "port");
        match crate::ssh::exec_output(&s, &auth.tenant_id, &id, "echo ssh-ok; pwd; hostname", 20).await {
            Ok((0, out)) => {
                let detail = format!("SSH / SFTP 连接正常 ({user}@{host}:{port})\n{}", out.trim());
                return Ok(Json(json!({ "ok": true, "detail": detail })));
            }
            ssh_res => {
                if let Ok((0, sftp_out)) = crate::upload::upload_files(&s, &auth.tenant_id, &id, &[], None).await {
                    let detail = format!("SFTP 文件传输可用（该账号未开放 SSH Shell 命令执行权限）\n{}", sftp_out.trim());
                    return Ok(Json(json!({ "ok": true, "detail": detail })));
                }
                let err_msg = match ssh_res {
                    Ok((_, out)) => out.chars().take(500).collect::<String>(),
                    Err(e) => e,
                };
                return Err(AppError::bad(format!("SSH / SFTP 连接失败: {err_msg}")));
            }
        }
    }
    let (code, out) = crate::upload::upload_files(&s, &auth.tenant_id, &id, &[], None).await.map_err(AppError::bad)?;
    if code == 0 { Ok(Json(json!({ "ok": true, "detail": out }))) }
    else { Err(AppError::bad(format!("连接失败: {}", out))) }
}

