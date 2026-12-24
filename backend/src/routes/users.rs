use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

use crate::{
    audit,
    auth::{self},
    error::ApiError,
    models::{RoleBrief, UserDto},
    AppState,
};

#[derive(Deserialize)]
pub struct ListQuery {
    q: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateUserReq {
    username: String,
    email: String,
    password: String,
    #[serde(default = "default_status")]
    status: String,
    #[serde(default)]
    role_ids: Vec<i64>,
}

fn default_status() -> String {
    "active".to_string()
}

#[derive(Deserialize)]
pub struct UpdateUserReq {
    username: Option<String>,
    email: Option<String>,
    password: Option<String>,
    status: Option<String>,
}

#[derive(Deserialize)]
pub struct SetRolesReq {
    role_ids: Vec<i64>,
}

#[derive(sqlx::FromRow)]
struct UserRow {
    id: i64,
    username: String,
    email: String,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn validate_status(status: &str) -> Result<(), ApiError> {
    if status == "active" || status == "disabled" {
        Ok(())
    } else {
        Err(ApiError::bad_request("状态只能为 active 或 disabled"))
    }
}

async fn load_user_dto(pool: &sqlx::PgPool, id: i64) -> Result<UserDto, ApiError> {
    let row: Option<UserRow> = sqlx::query_as(
        "SELECT id, username, email, status, created_at, updated_at FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Err(ApiError::not_found("用户不存在"));
    };
    let roles: Vec<RoleBrief> = sqlx::query_as::<_, (i64, String)>(
        "SELECT r.id, r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1 ORDER BY r.id",
    )
    .bind(id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(id, name)| RoleBrief { id, name })
    .collect();
    Ok(UserDto {
        id: row.id,
        username: row.username,
        email: row.email,
        status: row.status,
        roles,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

pub async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Vec<UserDto>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("user:read")?;

    let q = query.q.unwrap_or_default().trim().to_string();
    let rows: Vec<UserRow> = if q.is_empty() {
        sqlx::query_as(
            "SELECT id, username, email, status, created_at, updated_at FROM users \
             ORDER BY id ASC LIMIT 500",
        )
        .fetch_all(&state.pool)
        .await?
    } else {
        let pattern = format!("%{q}%");
        sqlx::query_as(
            "SELECT id, username, email, status, created_at, updated_at FROM users \
             WHERE username ILIKE $1 OR email ILIKE $1 ORDER BY id ASC LIMIT 500",
        )
        .bind(&pattern)
        .fetch_all(&state.pool)
        .await?
    };

    let links: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT ur.user_id, r.id, r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
         ORDER BY r.id",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut users: Vec<UserDto> = rows
        .into_iter()
        .map(|row| UserDto {
            id: row.id,
            username: row.username,
            email: row.email,
            status: row.status,
            roles: Vec::new(),
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
        .collect();

    for (user_id, role_id, role_name) in links {
        if let Some(user) = users.iter_mut().find(|u| u.id == user_id) {
            user.roles.push(RoleBrief {
                id: role_id,
                name: role_name,
            });
        }
    }
    Ok(Json(users))
}

pub async fn get_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<UserDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("user:read")?;
    Ok(Json(load_user_dto(&state.pool, id).await?))
}

pub async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateUserReq>,
) -> Result<Json<UserDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("user:write")?;

    let username = body.username.trim().to_string();
    let email = body.email.trim().to_lowercase();
    let status = body.status;
    auth::validate_username(&username)?;
    auth::validate_email(&email)?;
    auth::validate_password(&body.password)?;
    validate_status(&status)?;
    let hash = auth::hash_password(&body.password)?;

    let role_ids: Vec<i64> = body
        .role_ids
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !role_ids.is_empty() {
        // 分配角色同样属于角色管理权限，防止仅有 user:write 的账号借此提权（例如授予 admin）
        actor.require("role:manage")?;
    }
    let mut tx = state.pool.begin().await?;
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO users (username, email, password_hash, status) VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(&username)
    .bind(&email)
    .bind(&hash)
    .bind(&status)
    .fetch_one(&mut *tx)
    .await?;

    for role_id in &role_ids {
        let res = sqlx::query(
            "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE id = $2",
        )
        .bind(id)
        .bind(role_id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Err(ApiError::bad_request("包含不存在的角色"));
        }
    }
    tx.commit().await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "user.create",
        "user",
        &id.to_string(),
        &format!("创建用户 {username}（{email}）"),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_user_dto(&state.pool, id).await?))
}

pub async fn update_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateUserReq>,
) -> Result<Json<UserDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("user:write")?;

    let existing: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT username, email, status, password_hash FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((cur_username, cur_email, cur_status, cur_hash)) = existing else {
        return Err(ApiError::not_found("用户不存在"));
    };

    let old_username = cur_username.clone();
    let username = match body.username {
        Some(value) => value.trim().to_string(),
        None => cur_username,
    };
    let email = match body.email {
        Some(value) => value.trim().to_lowercase(),
        None => cur_email,
    };
    let cur_was_active = cur_status == "active";
    let status = body.status.unwrap_or(cur_status);
    auth::validate_username(&username)?;
    auth::validate_email(&email)?;
    validate_status(&status)?;
    if id == actor.id && status != "active" {
        return Err(ApiError::bad_request("不能禁用自己的账号"));
    }
    if cur_was_active
        && status == "disabled"
        && user_has_admin_role(&state.pool, id).await?
        && other_active_admins(&state.pool, id).await? == 0
    {
        return Err(ApiError::bad_request(
            "系统必须至少保留一个启用状态的管理员账号，不能禁用最后一个管理员",
        ));
    }

    let mut password_changed = false;
    let password_hash = match body.password {
        Some(password) if !password.is_empty() => {
            auth::validate_password(&password)?;
            password_changed = true;
            auth::hash_password(&password)?
        }
        _ => cur_hash,
    };

    let mut tx = state.pool.begin().await?;
    // 管理员保护的所有变更（禁用/删除/改角色）用同一事务级咨询锁串行化，避免并发请求同时通过预检
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(ADMIN_GUARD_LOCK_KEY)
        .execute(&mut *tx)
        .await?;
    let locked_status: Option<(String,)> =
        sqlx::query_as("SELECT status FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((locked_status,)) = locked_status else {
        return Err(ApiError::not_found("用户不存在"));
    };
    let locked_is_admin = user_has_admin_role(&mut *tx, id).await?;
    let locked_other_admins = if locked_is_admin {
        other_active_admins(&mut *tx, id).await?
    } else {
        0
    };
    if status == "disabled"
        && locked_status == "active"
        && locked_is_admin
        && locked_other_admins == 0
    {
        return Err(ApiError::bad_request(
            "系统必须至少保留一个启用状态的管理员账号，不能禁用最后一个管理员",
        ));
    }
    sqlx::query(
        "UPDATE users SET username = $1, email = $2, status = $3, password_hash = $4, updated_at = now() WHERE id = $5",
    )
    .bind(&username)
    .bind(&email)
    .bind(&status)
    .bind(&password_hash)
    .bind(id)
    .execute(&mut *tx)
    .await?;

    // 用户名变化时同步播放记录中的冗余用户名（播放记录随之改变；不触碰 .strm 文件）
    if username != old_username {
        sqlx::query("UPDATE play_records SET username = $1 WHERE user_id = $2")
            .bind(&username)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }

    if id == actor.id {
        if password_changed {
            sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
                .bind(id)
                .bind(&actor.session_hash)
                .execute(&mut *tx)
                .await?;
        }
    } else if password_changed || status == "disabled" {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    let mut detail = "更新了用户资料".to_string();
    if password_changed {
        detail.push_str("，并重置了密码");
    }
    if status == "disabled" {
        detail.push_str("，并禁用了账号");
    }
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "user.update",
        "user",
        &id.to_string(),
        &detail,
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_user_dto(&state.pool, id).await?))
}

pub async fn delete_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("user:write")?;
    if id == actor.id {
        return Err(ApiError::bad_request("不能删除当前登录的账号"));
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(ADMIN_GUARD_LOCK_KEY)
        .execute(&mut *tx)
        .await?;
    let existing: Option<(String, String)> =
        sqlx::query_as("SELECT username, status FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((username, target_status)) = existing else {
        return Err(ApiError::not_found("用户不存在"));
    };
    let target_is_admin = user_has_admin_role(&mut *tx, id).await?;
    let other_admins = if target_is_admin {
        other_active_admins(&mut *tx, id).await?
    } else {
        0
    };
    if target_status == "active" && target_is_admin && other_admins == 0 {
        return Err(ApiError::bad_request(
            "系统必须至少保留一个启用状态的管理员账号，不能删除最后一个管理员",
        ));
    }

    // 说明：删除用户仅依赖数据库外键级联删除（play_records / user_media_receipts / sessions 等），
    // 不会修改或删除磁盘上的任何 .strm 文件；本地媒体库保持原样。
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "user.delete",
        "user",
        &id.to_string(),
        &format!("删除用户 {username}"),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn set_roles(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<SetRolesReq>,
) -> Result<Json<UserDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("user:write")?;

    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(ADMIN_GUARD_LOCK_KEY)
        .execute(&mut *tx)
        .await?;
    let target: Option<(String, String)> =
        sqlx::query_as("SELECT username, status FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((target_name, target_status)) = target else {
        return Err(ApiError::not_found("用户不存在"));
    };

    let desired: Vec<i64> = body
        .role_ids
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    if !desired.is_empty() {
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM roles WHERE id = ANY($1)")
                .bind(&desired)
                .fetch_one(&mut *tx)
                .await?;
        if count != desired.len() as i64 {
            return Err(ApiError::bad_request("包含不存在的角色"));
        }
    }

    let admin_role_id: Option<i64> =
        sqlx::query_as::<_, (i64,)>("SELECT id FROM roles WHERE name = 'admin'")
            .fetch_optional(&mut *tx)
            .await?
            .map(|(rid,)| rid);
    let wants_admin = admin_role_id
        .map(|rid| desired.contains(&rid))
        .unwrap_or(false);
    let target_is_admin = user_has_admin_role(&mut *tx, id).await?;
    let other_admins = if target_is_admin {
        other_active_admins(&mut *tx, id).await?
    } else {
        0
    };
    if target_status == "active" && target_is_admin && !wants_admin && other_admins == 0 {
        return Err(ApiError::bad_request(
            "系统必须至少保留一个启用状态的管理员账号，不能移除最后一个管理员",
        ));
    }

    // 角色集合变化需要 role:manage 权限，防止仅有 user:write 的账号给自己/他人提权；
    // 也不允许改变自己的角色（避免管理员误操作把自己锁在门外）；角色集合未变化时放行。
    let current: Vec<(i64,)> =
        sqlx::query_as("SELECT role_id FROM user_roles WHERE user_id = $1 ORDER BY role_id")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    let current_ids: Vec<i64> = current.into_iter().map(|(role_id,)| role_id).collect();
    if current_ids != desired {
        actor.require("role:manage")?;
    }
    if id == actor.id {
        if current_ids != desired {
            return Err(ApiError::bad_request("不能修改自己的角色"));
        }
        tx.commit().await?;
        return Ok(Json(load_user_dto(&state.pool, id).await?));
    }

    sqlx::query("DELETE FROM user_roles WHERE user_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for role_id in &desired {
        sqlx::query(
            "INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(role_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let role_names: Vec<String> = if desired.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as::<_, (String,)>("SELECT name FROM roles WHERE id = ANY($1) ORDER BY name")
            .bind(&desired)
            .fetch_all(&state.pool)
            .await?
            .into_iter()
            .map(|(name,)| name)
            .collect()
    };
    let detail = if role_names.is_empty() {
        format!("清空了用户 {target_name} 的角色")
    } else {
        format!("将用户 {target_name} 的角色设置为：{}", role_names.join("、"))
    };
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "user.set_roles",
        "user",
        &id.to_string(),
        &detail,
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_user_dto(&state.pool, id).await?))
}

/// 目标用户当前是否拥有 admin 角色。
/// 管理员保护（禁用/删除/改角色）共用的事务级咨询锁 key，确保并发请求串行校验“最后一个管理员”。
const ADMIN_GUARD_LOCK_KEY: i64 = 0x6b75_6b69_6164_6d69;

/// 目标用户当前是否拥有 admin 角色。
async fn user_has_admin_role<'e, E>(executor: E, user_id: i64) -> Result<bool, ApiError>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1 AND r.name = 'admin'",
    )
    .bind(user_id)
    .fetch_one(executor)
    .await?;
    Ok(count > 0)
}

/// 除指定用户外，仍处于启用状态的管理员数量。
async fn other_active_admins<'e, E>(executor: E, exclude_user_id: i64) -> Result<i64, ApiError>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(DISTINCT u.id) FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
         WHERE r.name = 'admin' AND u.status = 'active' AND u.id <> $1",
    )
    .bind(exclude_user_id)
    .fetch_one(executor)
    .await?;
    Ok(count)
}
