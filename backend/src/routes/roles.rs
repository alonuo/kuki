use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    audit,
    auth::{self},
    error::ApiError,
    models::{PermissionDto, RoleDto},
    AppState,
};

#[derive(Deserialize)]
pub struct CreateRoleReq {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    permission_codes: Vec<String>,
}

#[derive(Deserialize)]
pub struct UpdateRoleReq {
    name: Option<String>,
    description: Option<String>,
    permission_codes: Option<Vec<String>>,
}

fn validate_role_name(name: &str) -> Result<(), ApiError> {
    let len = name.chars().count();
    let chars_ok = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !(2..=32).contains(&len) || !chars_ok {
        return Err(ApiError::bad_request(
            "角色名需为 2-32 位，只能包含字母、数字、下划线或短横线",
        ));
    }
    Ok(())
}

fn clean_description(description: &str) -> Result<String, ApiError> {
    let description = description.trim().to_string();
    if description.chars().count() > 200 {
        return Err(ApiError::bad_request("描述不能超过 200 个字符"));
    }
    Ok(description)
}

async fn load_role_dto(pool: &sqlx::PgPool, id: i64) -> Result<RoleDto, ApiError> {
    let row: Option<(i64, String, String, bool, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, name, description, is_system, created_at FROM roles WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some((id, name, description, is_system, created_at)) = row else {
        return Err(ApiError::not_found("角色不存在"));
    };
    let permissions: Vec<String> = sqlx::query_as::<_, (String,)>(
        "SELECT p.code FROM role_permissions rp JOIN permissions p ON p.id = rp.permission_id \
         WHERE rp.role_id = $1 ORDER BY p.code",
    )
    .bind(id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(code,)| code)
    .collect();
    Ok(RoleDto {
        id,
        name,
        description,
        is_system,
        permissions,
        created_at,
    })
}

pub async fn list_roles(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<RoleDto>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require_any(&["user:read", "role:manage"])?;

    let rows: Vec<(i64, String, String, bool, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, name, description, is_system, created_at FROM roles ORDER BY id",
    )
    .fetch_all(&state.pool)
    .await?;
    let links: Vec<(i64, String)> = sqlx::query_as(
        "SELECT rp.role_id, p.code FROM role_permissions rp \
         JOIN permissions p ON p.id = rp.permission_id ORDER BY p.code",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut roles: Vec<RoleDto> = rows
        .into_iter()
        .map(|(id, name, description, is_system, created_at)| RoleDto {
            id,
            name,
            description,
            is_system,
            permissions: Vec::new(),
            created_at,
        })
        .collect();
    for (role_id, code) in links {
        if let Some(role) = roles.iter_mut().find(|r| r.id == role_id) {
            role.permissions.push(code);
        }
    }
    Ok(Json(roles))
}

pub async fn list_permissions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<PermissionDto>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("role:manage")?;

    let rows: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT id, code, description FROM permissions ORDER BY id")
            .fetch_all(&state.pool)
            .await?;
    let permissions = rows
        .into_iter()
        .map(|(id, code, description)| PermissionDto {
            id,
            code,
            description,
        })
        .collect();
    Ok(Json(permissions))
}

pub async fn create_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateRoleReq>,
) -> Result<Json<RoleDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("role:manage")?;

    let name = body.name.trim().to_string();
    validate_role_name(&name)?;
    let description = clean_description(&body.description)?;
    let codes: Vec<String> = body
        .permission_codes
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut tx = state.pool.begin().await?;
    let (role_id,): (i64,) =
        sqlx::query_as("INSERT INTO roles (name, description) VALUES ($1, $2) RETURNING id")
            .bind(&name)
            .bind(&description)
            .fetch_one(&mut *tx)
            .await?;
    for code in &codes {
        let res = sqlx::query(
            "INSERT INTO role_permissions (role_id, permission_id) SELECT $1, id FROM permissions WHERE code = $2",
        )
        .bind(role_id)
        .bind(code)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Err(ApiError::bad_request(format!("未知权限：{code}")));
        }
    }
    tx.commit().await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "role.create",
        "role",
        &role_id.to_string(),
        &format!("创建角色 {name}，权限：{}", if codes.is_empty() { "无".into() } else { codes.join("、") }),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_role_dto(&state.pool, role_id).await?))
}

pub async fn update_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateRoleReq>,
) -> Result<Json<RoleDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("role:manage")?;

    let existing: Option<(String, String, bool)> =
        sqlx::query_as("SELECT name, description, is_system FROM roles WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    let Some((cur_name, cur_description, is_system)) = existing else {
        return Err(ApiError::not_found("角色不存在"));
    };

    let name = match body.name {
        Some(value) => {
            let value = value.trim().to_string();
            if is_system && value != cur_name {
                return Err(ApiError::bad_request("系统内置角色不可重命名"));
            }
            validate_role_name(&value)?;
            value
        }
        None => cur_name.clone(),
    };
    let description = match body.description {
        Some(value) => clean_description(&value)?,
        None => cur_description,
    };

    let codes: Option<Vec<String>> = body.permission_codes.map(|list| {
        list.into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    });

    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE roles SET name = $1, description = $2 WHERE id = $3")
        .bind(&name)
        .bind(&description)
        .bind(id)
        .execute(&mut *tx)
        .await?;

    // admin 角色的权限锁定不可修改；其余角色（包括内置 user 角色）可以调整权限
    if cur_name != "admin" {
        if let Some(codes) = &codes {
            sqlx::query("DELETE FROM role_permissions WHERE role_id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            for code in codes {
                let res = sqlx::query(
                    "INSERT INTO role_permissions (role_id, permission_id) SELECT $1, id FROM permissions WHERE code = $2",
                )
                .bind(id)
                .bind(code)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() == 0 {
                    return Err(ApiError::bad_request(format!("未知权限：{code}")));
                }
            }
        }
    }
    tx.commit().await?;

    let detail = match &codes {
        Some(list) if cur_name != "admin" => format!(
            "更新角色 {name}，权限：{}",
            if list.is_empty() {
                "无".to_string()
            } else {
                list.join("、")
            }
        ),
        _ => format!("更新角色 {name} 的描述"),
    };
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "role.update",
        "role",
        &id.to_string(),
        &detail,
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_role_dto(&state.pool, id).await?))
}

pub async fn delete_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("role:manage")?;

    let existing: Option<(String, bool)> =
        sqlx::query_as("SELECT name, is_system FROM roles WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    let Some((name, is_system)) = existing else {
        return Err(ApiError::not_found("角色不存在"));
    };
    if is_system {
        return Err(ApiError::bad_request("系统内置角色不可删除"));
    }

    sqlx::query("DELETE FROM roles WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "role.delete",
        "role",
        &id.to_string(),
        &format!("删除角色 {name}"),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}
