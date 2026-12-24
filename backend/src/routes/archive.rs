use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;

use crate::{
    archive::{self, ArchiveJob, ArchiveJobInput, ArchiveRunOutcome},
    audit, auth,
    error::ApiError,
    AppState,
};

#[derive(Debug, Deserialize)]
pub struct ArchiveRunReq {
    /// 默认预览；只有显式传入 `dry_run: false` 才会真正修改网盘。
    #[serde(default = "default_true")]
    dry_run: bool,
}

fn default_true() -> bool {
    true
}

pub async fn list_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ArchiveJob>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    Ok(Json(archive::list_jobs(&state.pool).await?))
}

pub async fn create_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<ArchiveJobInput>,
) -> Result<Json<ArchiveJob>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let job = archive::create_job(&state.pool, input, actor.id).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "archive.job_create",
        "archive_job",
        &job.id.to_string(),
        &format!(
            "创建云端整理任务「{}」：源目录 {} → 归档目录 {}（仅重命名/移动，不删除源文件）",
            job.name, job.source_dir, job.dest_dir
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(job))
}

pub async fn update_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(input): Json<ArchiveJobInput>,
) -> Result<Json<ArchiveJob>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let job = archive::update_job(&state.pool, id, input).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "archive.job_update",
        "archive_job",
        &id.to_string(),
        &format!(
            "更新云端整理任务「{}」：源目录 {} → 归档目录 {}，启用={}",
            job.name, job.source_dir, job.dest_dir, job.enabled
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(job))
}

pub async fn delete_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let job = archive::load_job(&state.pool, id).await?;
    archive::delete_job(&state.pool, id).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "archive.job_delete",
        "archive_job",
        &id.to_string(),
        &format!("删除云端整理任务「{}」（不会删除网盘或本地任何文件）", job.name),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn preview_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<ArchiveRunOutcome>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let job = archive::load_job(&state.pool, id).await?;
    let outcome = archive::run_job(&state, id, true).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "archive.preview",
        "archive_job",
        &id.to_string(),
        &format!("预览云端整理任务「{}」：{}", job.name, outcome.message),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(outcome))
}

pub async fn run_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<ArchiveRunReq>,
) -> Result<Json<ArchiveRunOutcome>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let job = archive::load_job(&state.pool, id).await?;
    let outcome = archive::run_job(&state, id, req.dry_run).await?;
    let action = if outcome.dry_run {
        "archive.preview"
    } else {
        "archive.run"
    };
    let detail = format!(
        "{}云端整理任务「{}」：{}",
        if outcome.dry_run { "预览" } else { "执行" },
        job.name,
        outcome.message
    );
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        action,
        "archive_job",
        &id.to_string(),
        &detail,
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(outcome))
}
