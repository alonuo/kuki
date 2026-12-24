//! 数据库功能区：仅保留整库备份下载与恢复（不再提供 SQL 终端、表数据浏览、
//! 维护、会话终止或自定义连接设置等高风险管理接口）。

use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::{audit, auth, config::Config, db_admin, error::ApiError, AppState};

const MAX_RESTORE_BYTES: usize = 64 * 1024 * 1024;

async fn require_db_admin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<auth::AuthUser, ApiError> {
    let actor = auth::require_user(state, headers).await?;
    actor.require("db:manage")?;
    Ok(actor)
}

fn apply_no_store(resp: &mut Response) {
    let headers = resp.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, private"),
    );
    headers.insert(
        HeaderName::from_static("pragma"),
        HeaderValue::from_static("no-cache"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
}

fn backup_dir(cfg: &Config) -> PathBuf {
    let base = Path::new(&cfg.db_config_file)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    base.join("db_backups")
}

async fn audit_restore_failed(
    state: &AppState,
    actor: &auth::AuthUser,
    headers: &HeaderMap,
    format_label: &str,
    reason: &str,
) {
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.restore_failed",
        "db",
        format_label,
        &format!("恢复备份失败：{reason}"),
        &audit::client_ip(headers),
    )
    .await;
}

pub async fn backup(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let backup = db_admin::create_backup(&state.pool).await?;
    let table_count = backup.tables.len();
    let row_count: usize = backup.tables.iter().map(|t| t.rows.len()).sum();
    let database = backup.database.clone();
    let body = serde_json::to_string(&backup)
        .map_err(|e| ApiError::internal(format!("备份序列化失败：{e}")))?;
    let filename = format!(
        "kuki-backup-{}.json",
        Utc::now().format("%Y%m%d%H%M%S")
    );
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.backup",
        "db",
        &database,
        &format!("导出整库备份：{table_count} 张表、{row_count} 行（JSON，含敏感字段，请妥善保管）"),
        &audit::client_ip(&headers),
    )
    .await;
    let disposition = format!("attachment; filename=\"{filename}\"");
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(v) = HeaderValue::from_str(&disposition) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    apply_no_store(&mut resp);
    Ok(resp)
}

#[derive(Deserialize)]
pub struct RestoreReq {
    content: String,
    #[serde(default)]
    format: Option<String>,
    /// 必须由调用方显式传 true；仅勾选确认还不够，防止空请求或误触恢复。
    #[serde(default)]
    confirm: bool,
}

#[derive(Serialize)]
pub struct RestoreResponse {
    pub ok: bool,
    pub format: String,
    pub tables: usize,
    pub rows: usize,
    pub message: String,
    /// 恢复前自动生成的本地备份路径（含敏感字段，仅管理员可见）。
    pub pre_restore_backup: String,
}

pub async fn restore(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RestoreReq>,
) -> Result<Response, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let format_label = body.format.clone().unwrap_or_else(|| "auto".to_string());
    if !body.confirm {
        audit_restore_failed(&state, &actor, &headers, &format_label, "缺少显式确认").await;
        return Err(ApiError::bad_request(
            "恢复操作需要显式确认（confirm=true）；请确认已了解覆盖式恢复风险",
        ));
    }
    if body.content.trim().is_empty() {
        audit_restore_failed(&state, &actor, &headers, &format_label, "恢复内容为空").await;
        return Err(ApiError::bad_request("恢复内容为空"));
    }
    if body.content.len() > MAX_RESTORE_BYTES {
        audit_restore_failed(&state, &actor, &headers, &format_label, "恢复内容超过 64 MB").await;
        return Err(ApiError::bad_request("恢复内容过大（最多 64 MB）"));
    }

    // 覆盖式恢复前先在服务器保存一份当前整库备份，恢复失败或误操作时可人工回退。
    let pre_backup = match db_admin::create_backup(&state.pool).await {
        Ok(b) => b,
        Err(e) => {
            let reason = format!("生成恢复前自动备份失败：{}", e.user_message());
            audit_restore_failed(&state, &actor, &headers, &format_label, &reason).await;
            return Err(e);
        }
    };
    let cfg = state.cfg();
    let pre_path = match db_admin::write_backup_file(&backup_dir(&cfg), "pre-restore", &pre_backup)
    {
        Ok(p) => p,
        Err(e) => {
            let reason = format!("保存恢复前自动备份失败：{}", e.user_message());
            audit_restore_failed(&state, &actor, &headers, &format_label, &reason).await;
            return Err(e);
        }
    };
    let pre_tables = pre_backup.tables.len();
    let pre_rows: usize = pre_backup.tables.iter().map(|t| t.rows.len()).sum();

    let outcome =
        match db_admin::restore_with_format(&state.pool, &body.content, body.format.as_deref())
            .await
        {
            Ok(o) => o,
            Err(e) => {
                let reason = format!(
                    "{}（恢复前自动备份：{}）",
                    e.user_message(),
                    pre_path.display()
                );
                audit_restore_failed(&state, &actor, &headers, &format_label, &reason).await;
                return Err(e);
            }
        };

    let response = RestoreResponse {
        ok: outcome.ok,
        format: outcome.format.clone(),
        tables: outcome.tables,
        rows: outcome.rows,
        message: outcome.message.clone(),
        pre_restore_backup: pre_path.to_string_lossy().to_string(),
    };
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.restore",
        "db",
        &outcome.format,
        &format!(
            "恢复备份（{}）：{}；恢复前已自动备份 {pre_tables} 张表、{pre_rows} 行到 {}",
            outcome.format,
            outcome.message,
            pre_path.display()
        ),
        &audit::client_ip(&headers),
    )
    .await;
    let mut resp = Json(response).into_response();
    apply_no_store(&mut resp);
    Ok(resp)
}
