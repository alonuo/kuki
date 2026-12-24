use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    audit, auth, cloud, cloud_driver,
    error::ApiError,
    models::CloudMountDto,
    AppState,
};

#[derive(Deserialize)]
pub struct CreateMountReq {
    name: String,
    provider: String,
    #[serde(default)]
    remote_root: String,
    #[serde(default)]
    mount_path: String,
}

#[derive(Deserialize)]
pub struct UpdateMountReq {
    name: Option<String>,
    remote_root: Option<String>,
    mount_path: Option<String>,
    status: Option<String>,
}

#[derive(Deserialize)]
pub struct LsQuery {
    #[serde(default)]
    dir: String,
}

fn clean_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim().to_string();
    let len = name.chars().count();
    if len == 0 || len > 64 {
        return Err(ApiError::bad_request("挂载名称长度需为 1-64 个字符"));
    }
    Ok(name)
}

fn clean_remote_root(root: &str) -> Result<String, ApiError> {
    let root = root.trim().to_string();
    let root = if root.is_empty() { "0".to_string() } else { root };
    if root.chars().count() > 128 || root.chars().any(|c| c.is_whitespace()) {
        return Err(ApiError::bad_request(
            "远端根目录 ID 不能包含空白字符且不超过 128 个字符（根目录为 0）",
        ));
    }
    Ok(root)
}

fn clean_mount_path(path: &str) -> Result<String, ApiError> {
    let path = path.trim().to_string();
    let path = if path.is_empty() { "/".to_string() } else { path };
    if !path.starts_with('/') || path.chars().count() > 128 || path.chars().any(|c| c.is_whitespace())
    {
        return Err(ApiError::bad_request(
            "挂载路径需以 / 开头，不含空白字符且不超过 128 个字符",
        ));
    }
    Ok(path)
}

fn clean_status(status: &str) -> Result<String, ApiError> {
    match status {
        "mounted" | "disabled" => Ok(status.to_string()),
        _ => Err(ApiError::bad_request("状态只能为 mounted 或 disabled")),
    }
}

fn to_dto(row: (i64, String, String, String, String, String, DateTime<Utc>, DateTime<Utc>)) -> CloudMountDto {
    CloudMountDto {
        id: row.0,
        name: row.1,
        provider: row.2,
        remote_root: row.3,
        mount_path: row.4,
        status: row.5,
        created_at: row.6,
        updated_at: row.7,
    }
}

type MountRow = (i64, String, String, String, String, String, DateTime<Utc>, DateTime<Utc>);

async fn load_mount(pool: &sqlx::PgPool, id: i64) -> Result<CloudMountDto, ApiError> {
    let row: Option<MountRow> = sqlx::query_as(
        "SELECT id, name, provider, remote_root, mount_path, status, created_at, updated_at \
         FROM cloud_mounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.map(to_dto).ok_or_else(|| ApiError::not_found("挂载不存在"))
}

pub async fn list_mounts(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<CloudMountDto>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("cloud:mount")?;

    let rows: Vec<MountRow> = sqlx::query_as(
        "SELECT id, name, provider, remote_root, mount_path, status, created_at, updated_at \
         FROM cloud_mounts ORDER BY id ASC",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows.into_iter().map(to_dto).collect()))
}

pub async fn create_mount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateMountReq>,
) -> Result<Json<CloudMountDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("cloud:mount")?;

    let name = clean_name(&body.name)?;
    let provider = cloud::validate_provider(&body.provider)?;
    let remote_root = clean_remote_root(&body.remote_root)?;
    let mount_path = clean_mount_path(&body.mount_path)?;

    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO cloud_mounts (name, provider, remote_root, mount_path, created_by) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(&name)
    .bind(provider)
    .bind(&remote_root)
    .bind(&mount_path)
    .bind(actor.id)
    .fetch_one(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "mount.create",
        "mount",
        &id.to_string(),
        &format!("创建网盘挂载「{name}」：{provider} → {mount_path}（远端根目录 {remote_root}，只读浏览）"),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_mount(&state.pool, id).await?))
}

pub async fn update_mount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateMountReq>,
) -> Result<Json<CloudMountDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("cloud:mount")?;

    let existing = load_mount(&state.pool, id).await?;
    let name = match body.name {
        Some(v) => clean_name(&v)?,
        None => existing.name,
    };
    let remote_root = match body.remote_root {
        Some(v) => clean_remote_root(&v)?,
        None => existing.remote_root,
    };
    let mount_path = match body.mount_path {
        Some(v) => clean_mount_path(&v)?,
        None => existing.mount_path,
    };
    let status = match body.status {
        Some(v) => clean_status(&v)?,
        None => existing.status,
    };

    sqlx::query(
        "UPDATE cloud_mounts SET name = $1, remote_root = $2, mount_path = $3, status = $4, \
         updated_at = now() WHERE id = $5",
    )
    .bind(&name)
    .bind(&remote_root)
    .bind(&mount_path)
    .bind(&status)
    .bind(id)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "mount.update",
        "mount",
        &id.to_string(),
        &format!("更新网盘挂载「{name}」（{provider_status}，远端根目录 {remote_root}，路径 {mount_path}）", provider_status = status),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_mount(&state.pool, id).await?))
}

pub async fn delete_mount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("cloud:mount")?;

    let existing = load_mount(&state.pool, id).await?;
    // 级联删除同步任务前，先按任务记录清理其生成的本地 .strm（与「删除任务」一致；不触碰网盘远端文件）
    let jobs = crate::strm::list_jobs_by_mount(&state.pool, id).await?;
    let mut removed_local_files = 0i64;
    if jobs
        .iter()
        .any(|job| crate::strm::is_job_running(job.id))
    {
        return Err(ApiError::conflict(
            "该挂载下有同步任务正在运行，请稍后再删除",
        ));
    }
    for job in &jobs {
        removed_local_files += crate::strm::cleanup_job_files(&state, job).await;
    }
    sqlx::query("DELETE FROM cloud_mounts WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "mount.delete",
        "mount",
        &id.to_string(),
        &format!(
            "删除网盘挂载「{}」（移除本地挂载记录并清理其任务的本地 .strm 文件 {} 个，不会删除网盘中的任何文件）",
            existing.name, removed_local_files
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "ok": true,
        "remote_untouched": true,
        "removed_local_files": removed_local_files
    })))
}

/// 浏览挂载目录：使用当前管理员自己绑定的对应网盘 CK，只读列出远端目录内容。
pub async fn ls_mount(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(query): Query<LsQuery>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("cloud:mount")?;

    let mount = load_mount(&state.pool, id).await?;
    if mount.status != "mounted" {
        return Err(ApiError::bad_request("该挂载已停用，请先启用后再浏览"));
    }

    let dir = query.dir.trim().to_string();
    let dir = if dir.is_empty() {
        mount.remote_root.clone()
    } else {
        dir
    };

    let cookie: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(actor.id)
    .bind(&mount.provider)
    .fetch_optional(&state.pool)
    .await?;
    let Some((ciphertext,)) = cookie else {
        return Err(ApiError::bad_request(format!(
            "请先在同账号的“网盘账号”页面绑定 {} 网盘 CK，再浏览挂载目录",
            mount.provider
        )));
    };
    let plain_cookie = cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;

    let entries = cloud_driver::list_dir(
        state.config.cloud_driver_mock,
        &mount.provider,
        &plain_cookie,
        &dir,
    )
    .await?;

    Ok(Json(json!({
        "mount_id": mount.id,
        "mount_name": mount.name,
        "provider": mount.provider,
        "dir": dir,
        "read_only": true,
        "entries": entries
    })))
}
