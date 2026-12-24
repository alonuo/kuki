use axum::{
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    audit,
    auth::{self, SESSION_TTL_SECS},
    error::ApiError,
    models::Me,
    AppState,
};

#[derive(Deserialize)]
pub struct RegisterReq {
    username: String,
    email: String,
    password: String,
}

#[derive(Deserialize)]
pub struct LoginReq {
    identifier: String,
    password: String,
}

#[derive(Deserialize)]
pub struct ChangePasswordReq {
    old_password: String,
    new_password: String,
}

#[derive(Deserialize)]
pub struct ForgotPasswordReq {
    email: String,
}

#[derive(Deserialize)]
pub struct ResetPasswordReq {
    token: String,
    new_password: String,
}

fn with_cookie<T: serde::Serialize>(value: T, cookie: String) -> Response {
    (auth::set_cookie_headers(&cookie), Json(value)).into_response()
}

async fn is_admin_user(state: &AppState, user_id: i64) -> Result<bool, ApiError> {
    let (is_admin,): (bool,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1 AND r.name = 'admin')",
    )
    .bind(user_id)
    .fetch_one(&state.pool)
    .await?;
    Ok(is_admin)
}

async fn me_payload(state: &AppState, user_id: i64) -> Result<Me, ApiError> {
    let (id, username, email): (i64, String, String) =
        sqlx::query_as("SELECT id, username, email FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_one(&state.pool)
            .await?;
    let permissions = auth::user_permissions(&state.pool, id).await?;
    let is_admin = is_admin_user(state, id).await?;
    Ok(Me {
        id,
        username,
        email,
        permissions,
        is_admin,
    })
}

pub async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RegisterReq>,
) -> Result<Response, ApiError> {
    let username = body.username.trim().to_string();
    let email = body.email.trim().to_lowercase();
    auth::validate_username(&username)?;
    auth::validate_email(&email)?;
    auth::validate_password(&body.password)?;
    let hash = auth::hash_password(&body.password)?;

    let mut tx = state.pool.begin().await?;
    let (user_id,): (i64,) = sqlx::query_as(
        "INSERT INTO users (username, email, password_hash) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(&username)
    .bind(&email)
    .bind(&hash)
    .fetch_one(&mut *tx)
    .await?;

    let role: Option<(i64,)> = sqlx::query_as("SELECT id FROM roles WHERE name = 'user'")
        .fetch_optional(&mut *tx)
        .await?;
    if let Some((role_id,)) = role {
        sqlx::query(
            "INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(user_id)
        .bind(role_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    audit::log(
        &state.pool,
        Some(user_id),
        &username,
        "auth.register",
        "user",
        &user_id.to_string(),
        "用户注册",
        &audit::client_ip(&headers),
    )
    .await;

    let token = auth::create_session(&state.pool, user_id).await?;
    let me = me_payload(&state, user_id).await?;
    Ok(with_cookie(
        me,
        auth::session_cookie(&token, state.cfg().cookie_secure),
    ))
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LoginReq>,
) -> Result<Response, ApiError> {
    let client_ip = audit::client_ip(&headers);
    check_login_rate_limit(&state, &client_ip).await?;
    let identifier = body.identifier.trim();
    let row: Option<(i64, String, String, String, String)> = sqlx::query_as(
        "SELECT id, username, email, password_hash, status FROM users \
         WHERE username = $1 OR email = $2 LIMIT 1",
    )
    .bind(identifier)
    .bind(identifier.to_lowercase())
    .fetch_optional(&state.pool)
    .await?;

    let Some((id, username, _email, password_hash, status)) = row else {
        audit::log(
            &state.pool,
            None,
            identifier,
            "auth.login_failed",
            "user",
            "",
            "用户名或密码错误",
            &audit::client_ip(&headers),
        )
        .await;
        return Err(ApiError::unauthorized("用户名或密码错误"));
    };

    if !auth::verify_password(&body.password, &password_hash) {
        audit::log(
            &state.pool,
            Some(id),
            &username,
            "auth.login_failed",
            "user",
            &id.to_string(),
            "密码错误",
            &audit::client_ip(&headers),
        )
        .await;
        return Err(ApiError::unauthorized("用户名或密码错误"));
    }

    if status != "active" {
        audit::log(
            &state.pool,
            Some(id),
            &username,
            "auth.login_failed",
            "user",
            &id.to_string(),
            "账号已被禁用",
            &audit::client_ip(&headers),
        )
        .await;
        return Err(ApiError::forbidden("账号已被禁用，请联系管理员"));
    }

    let token = auth::create_session(&state.pool, id).await?;
    audit::log(
        &state.pool,
        Some(id),
        &username,
        "auth.login",
        "user",
        &id.to_string(),
        "登录成功",
        &audit::client_ip(&headers),
    )
    .await;
    let me = me_payload(&state, id).await?;
    Ok(with_cookie(
        me,
        auth::session_cookie(&token, state.cfg().cookie_secure),
    ))
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(user) = auth::optional_user(&state, &headers).await? {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(&user.session_hash)
            .execute(&state.pool)
            .await?;
        audit::log(
            &state.pool,
            Some(user.id),
            &user.username,
            "auth.logout",
            "user",
            &user.id.to_string(),
            "退出登录",
            &audit::client_ip(&headers),
        )
        .await;
    }
    Ok(with_cookie(
        json!({ "ok": true }),
        auth::clear_session_cookie(state.cfg().cookie_secure),
    ))
}

pub async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Me>, ApiError> {
    let user = auth::require_user(&state, &headers).await?;
    let is_admin = is_admin_user(&state, user.id).await?;
    Ok(Json(Me {
        id: user.id,
        username: user.username,
        email: user.email,
        permissions: user.permissions,
        is_admin,
    }))
}

pub async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ChangePasswordReq>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&state, &headers).await?;
    let (current_hash,): (String,) = sqlx::query_as("SELECT password_hash FROM users WHERE id = $1")
        .bind(user.id)
        .fetch_one(&state.pool)
        .await?;
    if !auth::verify_password(&body.old_password, &current_hash) {
        return Err(ApiError::bad_request("原密码不正确"));
    }
    auth::validate_password(&body.new_password)?;
    let new_hash = auth::hash_password(&body.new_password)?;

    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE users SET password_hash = $1, updated_at = now() WHERE id = $2")
        .bind(&new_hash)
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
        .bind(user.id)
        .bind(&user.session_hash)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    audit::log(
        &state.pool,
        Some(user.id),
        &user.username,
        "auth.password_change",
        "user",
        &user.id.to_string(),
        "修改了自己的密码",
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn forgot_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ForgotPasswordReq>,
) -> Result<Json<Value>, ApiError> {
    let ip = audit::client_ip(&headers);
    check_password_reset_rate_limit(&state, &ip).await?;
    let email = body.email.trim().to_lowercase();
    let row: Option<(i64, String, String)> =
        sqlx::query_as("SELECT id, username, status FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await?;

    // 统一响应（不暴露邮箱是否存在；SMTP 发送失败也返回同样的结果，只记录服务端日志）
    let mut payload = json!({
        "ok": true,
        "message": "如果该邮箱对应已激活的账号，系统已发送重置密码邮件（30 分钟内有效）；未收到请检查垃圾邮件或稍后重试",
        "reset_token": Value::Null
    });
    let mut audit_user: Option<(i64, String)> = None;
    let mut audit_detail = "申请重置密码（未匹配到已激活账号）".to_string();

    if let Some((user_id, username, status)) = row {
        if status == "active" {
            audit_user = Some((user_id, username.clone()));
            let raw_token = auth::random_token(48);
            let token_hash = auth::sha256_hex(&raw_token);
            sqlx::query(
                "UPDATE password_reset_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL",
            )
            .bind(user_id)
            .execute(&state.pool)
            .await?;
            sqlx::query(
                "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at) \
                 VALUES ($1, $2, now() + interval '30 minutes')",
            )
            .bind(user_id)
            .bind(&token_hash)
            .execute(&state.pool)
            .await?;

            let cfg = state.cfg();
            if let Some(smtp) = cfg.smtp.as_ref() {
                match crate::mail::send_reset_email(
                    smtp,
                    &email,
                    &username,
                    &raw_token,
                    &cfg.app_base_url,
                )
                .await
                {
                    Ok(()) => {
                        audit_detail = "申请重置密码（邮件已发送）".to_string();
                        tracing::info!(user = %username, "重置密码邮件已发送");
                    }
                    Err(e) => {
                        audit_detail = "申请重置密码（邮件发送失败）".to_string();
                        tracing::error!(user = %username, "发送重置密码邮件失败：{e:?}");
                        if let Err(e2) = sqlx::query(
                            "UPDATE password_reset_tokens SET used_at = now() WHERE token_hash = $1",
                        )
                        .bind(&token_hash)
                        .execute(&state.pool)
                        .await
                        {
                            tracing::warn!("作废未送达的重置令牌失败：{e2}");
                        }
                    }
                }
            } else {
                audit_detail = "申请重置密码".to_string();
                tracing::info!(
                    user = %username,
                    "未配置 SMTP，已生成密码重置令牌（开发模式会随响应返回）"
                );
            }

            if cfg.expose_reset_token {
                payload["reset_token"] = Value::String(raw_token);
            }
        }
    }

    let (actor_id, actor_name, target_id) = match &audit_user {
        Some((uid, name)) => (Some(*uid), name.clone(), uid.to_string()),
        None => (None, email.clone(), String::new()),
    };
    audit::log(
        &state.pool,
        actor_id,
        &actor_name,
        "auth.password_reset_request",
        "user",
        &target_id,
        &audit_detail,
        &ip,
    )
    .await;

    Ok(Json(payload))
}

pub async fn reset_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ResetPasswordReq>,
) -> Result<Json<Value>, ApiError> {
    // 先校验并计算新密码哈希，再原子消费令牌（密码不合规时不会消耗令牌）
    auth::validate_password(&body.new_password)?;
    let new_hash = auth::hash_password(&body.new_password)?;
    let token_hash = auth::sha256_hex(body.token.trim());

    let mut tx = state.pool.begin().await?;
    // 原子消费令牌并校验账号仍为 active：并发提交同一令牌时只有一个请求能成功
    let row: Option<(i64,)> = sqlx::query_as(
        "UPDATE password_reset_tokens t SET used_at = now() FROM users u \
         WHERE t.token_hash = $1 AND t.used_at IS NULL AND t.expires_at > now() \
           AND u.id = t.user_id AND u.status = 'active' \
         RETURNING t.user_id",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((user_id,)) = row else {
        let _ = tx.rollback().await;
        return Err(ApiError::bad_request("重置令牌无效、已过期或账号已被禁用"));
    };
    let (username,): (String,) = sqlx::query_as("SELECT username FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("UPDATE users SET password_hash = $1, updated_at = now() WHERE id = $2")
        .bind(&new_hash)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    audit::log(
        &state.pool,
        Some(user_id),
        &username,
        "auth.password_reset",
        "user",
        &user_id.to_string(),
        "通过重置令牌修改了密码，所有会话已失效",
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

/// 登录限流：同一来源 IP 在窗口内失败次数达到上限后返回 429。
pub(crate) async fn check_login_rate_limit(state: &AppState, ip: &str) -> Result<(), ApiError> {
    let (failed,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs WHERE action = 'auth.login_failed' AND ip = $1 \
         AND created_at > now() - ($2::double precision * interval '1 second')",
    )
    .bind(ip)
    .bind(state.cfg().login_rate_limit_window_secs as f64)
    .fetch_one(&state.pool)
    .await?;
    if failed >= state.cfg().login_rate_limit_max {
        return Err(ApiError::TooManyRequests(format!(
            "登录失败次数过多，请 {} 分钟后再试",
            (state.cfg().login_rate_limit_window_secs + 59) / 60
        )));
    }
    Ok(())
}

/// 忘记密码限流：同一来源 IP 在窗口内最多提交 N 次重置申请（复用登录限流配置与审计表）。
async fn check_password_reset_rate_limit(state: &AppState, ip: &str) -> Result<(), ApiError> {
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs WHERE action = 'auth.password_reset_request' AND ip = $1 \
         AND created_at > now() - ($2::double precision * interval '1 second')",
    )
    .bind(ip)
    .bind(state.cfg().login_rate_limit_window_secs as f64)
    .fetch_one(&state.pool)
    .await?;
    if count >= state.cfg().login_rate_limit_max {
        return Err(ApiError::TooManyRequests(
            "重置密码申请过于频繁，请稍后再试".to_string(),
        ));
    }
    Ok(())
}
