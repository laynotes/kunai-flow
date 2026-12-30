use super::*;

// ─────────────── 认证 / 租户 / 成员 ───────────────

#[derive(Deserialize)]
pub(super) struct LoginReq { username: String, password: String, tenant_id: Option<String> }

fn is_default_admin_password(username: &str, salt: &str, stored_hash: &str) -> bool {
    username == "admin" && crypto::ct_eq(&crypto::hash_password("kunaiflow123", salt), stored_hash)
}

pub(super) async fn login(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LoginReq>,
) -> ApiResult<Json<Value>> {
    let client_ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').next().unwrap_or("").trim())
        .filter(|v| !v.is_empty())
        .unwrap_or("local");
    let limit_key = format!("{client_ip}:{}", req.username.trim().to_ascii_lowercase());
    if let Err(wait_secs) = s.check_login_allowed(&limit_key).await {
        return Err(AppError::too_many(format!("登录失败次数过多，请在 {wait_secs} 秒后重试")));
    }

    let row = match sqlx::query("SELECT id, username, password_hash, salt FROM app_user WHERE username = $1")
        .bind(&req.username).fetch_optional(&s.db).await?
    {
        Some(r) => r,
        None => {
            s.record_login_failure(&limit_key).await;
            return Err(AppError::unauthorized("用户名或密码错误"));
        }
    };
    let stored = db::col_str(&row, "password_hash");
    let salt = db::col_str(&row, "salt");
    if !crypto::ct_eq(&crypto::hash_password(&req.password, &salt), &stored) {
        s.record_login_failure(&limit_key).await;
        return Err(AppError::unauthorized("用户名或密码错误"));
    }
    s.clear_login_failures(&limit_key).await;
    let default_pw = is_default_admin_password(&req.username, &salt, &stored);
    let uid = db::col_str(&row, "id");
    let tid = req.tenant_id.unwrap_or_else(|| "default".into());
    let mem = sqlx::query("SELECT role FROM tenant_member WHERE user_id = $1 AND tenant_id = $2")
        .bind(&uid).bind(&tid).fetch_optional(&s.db).await?;
    let role = if let Some(m) = mem {
        db::col_str(&m, "role")
    } else {
        let first = sqlx::query("SELECT tenant_id, role FROM tenant_member WHERE user_id = $1 ORDER BY created_at LIMIT 1")
            .bind(&uid).fetch_optional(&s.db).await?;
        let Some(first) = first else { return Err(AppError::forbidden("账号未加入任何团队")); };
        let tid = db::col_str(&first, "tenant_id");
        let r = db::col_str(&first, "role");
        return Ok(Json(finish_login(&s, &uid, &req.username, &tid, &r, default_pw).await?));
    };
    Ok(Json(finish_login(&s, &uid, &req.username, &tid, &role, default_pw).await?))
}

pub(super) async fn finish_login(
    s: &Arc<AppState>,
    uid: &str,
    username: &str,
    tid: &str,
    role: &str,
    default_password: bool,
) -> Result<Value, AppError> {
    let token = crate::auth::issue_token(&s.db, uid, tid).await?;
    db::audit(&s.db, tid, &format!("user:{username}"), "auth.login", "user", uid, "ok", "").await;
    Ok(json!({
        "token": token,
        "user": {
            "id": uid,
            "username": username,
            "tenant_id": tid,
            "role": role,
            "default_password": default_password
        }
    }))
}

pub(super) async fn issue_ticket(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    if auth.is_script_token {
        return Err(AppError::forbidden("脚本触发令牌不可申请短时流式票据"));
    }
    let ticket = s.issue_stream_ticket(&auth).await;
    Ok(Json(json!({ "ticket": ticket, "expires_in": 60 })))
}

pub(super) async fn logout(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    sqlx::query("DELETE FROM session WHERE token = $1").bind(&auth.token).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn me(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let trows = sqlx::query("SELECT t.id, t.name FROM tenant t JOIN tenant_member m ON m.tenant_id = t.id WHERE m.user_id = $1")
        .bind(&auth.user_id).fetch_all(&s.db).await?;
    let tenants: Vec<Value> = trows.iter().map(|r| json!({ "id": db::col_str(r, "id"), "name": db::col_str(r, "name") })).collect();
    let default_password = if auth.username == "admin" {
        sqlx::query("SELECT password_hash, salt FROM app_user WHERE id = $1")
            .bind(&auth.user_id)
            .fetch_optional(&s.db)
            .await?
            .map(|r| is_default_admin_password(&auth.username, &db::col_str(&r, "salt"), &db::col_str(&r, "password_hash")))
            .unwrap_or(false)
    } else {
        false
    };
    Ok(Json(json!({
        "id": auth.user_id,
        "username": auth.username,
        "tenant_id": auth.tenant_id,
        "role": auth.role,
        "default_password": default_password,
        "tenants": tenants
    })))
}

#[derive(Deserialize)]
pub(super) struct ChangePwReq { old_password: String, new_password: String }
pub(super) async fn change_password(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<ChangePwReq>) -> ApiResult<Json<Value>> {
    if req.new_password.len() < 8 { return Err(AppError::bad("新密码长度至少 8 位")); }
    let row = sqlx::query("SELECT password_hash, salt FROM app_user WHERE id = $1").bind(&auth.user_id).fetch_one(&s.db).await?;
    if !crypto::ct_eq(&crypto::hash_password(&req.old_password, &db::col_str(&row, "salt")), &db::col_str(&row, "password_hash")) {
        return Err(AppError::bad("原密码不正确"));
    }
    let salt = hex::encode(rand::random::<[u8; 16]>());
    let h = crypto::hash_password(&req.new_password, &salt);
    sqlx::query("UPDATE app_user SET password_hash = $1, salt = $2 WHERE id = $3").bind(h).bind(salt).bind(&auth.user_id).execute(&s.db).await?;
    sqlx::query("DELETE FROM session WHERE user_id = $1 AND token != $2").bind(&auth.user_id).bind(&auth.token).execute(&s.db).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct SwitchTenantReq { tenant_id: String }
pub(super) async fn switch_tenant(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<SwitchTenantReq>) -> ApiResult<Json<Value>> {
    let m = sqlx::query("SELECT role FROM tenant_member WHERE user_id = $1 AND tenant_id = $2")
        .bind(&auth.user_id).bind(&req.tenant_id).fetch_optional(&s.db).await?
        .ok_or_else(|| AppError::forbidden("不是该团队成员"))?;
    let role = db::col_str(&m, "role");
    let token = crate::auth::issue_token(&s.db, &auth.user_id, &req.tenant_id).await?;
    Ok(Json(json!({ "token": token, "user": { "id": auth.user_id, "username": auth.username, "tenant_id": req.tenant_id, "role": role } })))
}

pub(super) async fn list_tenants(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT t.id, t.name, m.role FROM tenant t JOIN tenant_member m ON m.tenant_id = t.id WHERE m.user_id = $1")
        .bind(&auth.user_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({ "id": db::col_str(r, "id"), "name": db::col_str(r, "name"), "role": db::col_str(r, "role") })).collect())))
}

#[derive(Deserialize)]
pub(super) struct CreateTenantReq { name: String }
pub(super) async fn create_tenant(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<CreateTenantReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if req.name.trim().is_empty() { return Err(AppError::bad("租户名称不能为空")); }
    let tid = db::new_id();
    sqlx::query("INSERT INTO tenant (id, name, created_at) VALUES ($1, $2, $3)").bind(&tid).bind(req.name.trim()).bind(db::now_ts()).execute(&s.db).await?;
    sqlx::query("INSERT INTO tenant_member (id, tenant_id, user_id, role, created_at) VALUES ($1, $2, $3, 'admin', $4)")
        .bind(db::new_id()).bind(&tid).bind(&auth.user_id).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "tenant.create", "tenant", &tid, "ok", &req.name).await;
    Ok(Json(json!({ "id": tid })))
}

pub(super) async fn list_members(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    let rows = sqlx::query("SELECT u.id, u.username, m.role, m.created_at FROM tenant_member m JOIN app_user u ON u.id = m.user_id WHERE m.tenant_id = $1 ORDER BY m.created_at")
        .bind(&auth.tenant_id).fetch_all(&s.db).await?;
    Ok(Json(Value::Array(rows.iter().map(|r| json!({
        "id": db::col_str(r, "id"), "name": db::col_str(r, "username"), "username": db::col_str(r, "username"),
        "email": format!("{}@local", db::col_str(r, "username")), "role": db::col_str(r, "role"), "joined_at": db::col_str(r, "created_at"),
        "joinedAt": db::col_str(r, "created_at")
    })).collect())))
}

#[derive(Deserialize)]
pub(super) struct AddMemberReq { username: String, password: Option<String>, role: String }
pub(super) async fn add_member(State(s): State<Arc<AppState>>, auth: Auth, Json(req): Json<AddMemberReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if !["admin", "member", "viewer"].contains(&req.role.as_str()) { return Err(AppError::bad("非法角色")); }
    let username = req.username.trim().to_string();
    if username.is_empty() { return Err(AppError::bad("用户名不能为空")); }
    let existing = sqlx::query("SELECT id FROM app_user WHERE username = $1").bind(&username).fetch_optional(&s.db).await?;
    let uid = if let Some(u) = existing {
        db::col_str(&u, "id")
    } else {
        let pw = req.password.clone().unwrap_or_else(|| "KunFlow@2026".into());
        if pw.len() < 8 { return Err(AppError::bad("初始密码至少 8 位")); }
        let salt = hex::encode(rand::random::<[u8; 16]>());
        let h = crypto::hash_password(&pw, &salt);
        let id = db::new_id();
        sqlx::query("INSERT INTO app_user (id, username, password_hash, salt, created_at) VALUES ($1, $2, $3, $4, $5)")
            .bind(&id).bind(&username).bind(h).bind(salt).bind(db::now_ts()).execute(&s.db).await?;
        id
    };
    let exists_mem = sqlx::query("SELECT id FROM tenant_member WHERE user_id = $1 AND tenant_id = $2").bind(&uid).bind(&auth.tenant_id).fetch_optional(&s.db).await?;
    if exists_mem.is_some() { return Err(AppError::bad("该用户已是团队成员")); }
    sqlx::query("INSERT INTO tenant_member (id, tenant_id, user_id, role, created_at) VALUES ($1, $2, $3, $4, $5)")
        .bind(db::new_id()).bind(&auth.tenant_id).bind(&uid).bind(&req.role).bind(db::now_ts()).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "member.add", "user", &uid, "ok", &format!("username={username} role={}", req.role)).await;
    Ok(Json(json!({ "id": uid })))
}

#[derive(Deserialize)]
pub(super) struct UpdateMemberReq { role: String }
pub(super) async fn update_member(State(s): State<Arc<AppState>>, auth: Auth, Path(user_id): Path<String>, Json(req): Json<UpdateMemberReq>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if user_id == auth.user_id { return Err(AppError::bad("不能修改自己的角色（避免误操作锁死）")); }
    if !["admin", "member", "viewer"].contains(&req.role.as_str()) { return Err(AppError::bad("非法角色")); }
    sqlx::query("UPDATE tenant_member SET role = $1 WHERE user_id = $2 AND tenant_id = $3")
        .bind(&req.role).bind(&user_id).bind(&auth.tenant_id).execute(&s.db).await?;
    sqlx::query("DELETE FROM session WHERE user_id = $1 AND tenant_id = $2").bind(&user_id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "member.role", "user", &user_id, "ok", &req.role).await;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn remove_member(State(s): State<Arc<AppState>>, auth: Auth, Path(user_id): Path<String>) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    if user_id == auth.user_id { return Err(AppError::bad("不能移除自己")); }
    sqlx::query("DELETE FROM tenant_member WHERE user_id = $1 AND tenant_id = $2").bind(&user_id).bind(&auth.tenant_id).execute(&s.db).await?;
    sqlx::query("DELETE FROM session WHERE user_id = $1 AND tenant_id = $2").bind(&user_id).bind(&auth.tenant_id).execute(&s.db).await?;
    db::audit(&s.db, &auth.tenant_id, &auth.actor(), "member.remove", "user", &user_id, "ok", "").await;
    Ok(Json(json!({ "ok": true })))
}

