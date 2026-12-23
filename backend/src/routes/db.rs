use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{audit, auth, db_admin, error::ApiError, AppState};

async fn require_db_admin(state: &AppState, headers: &HeaderMap) -> Result<auth::AuthUser, ApiError> {
    let actor = auth::require_user(state, headers).await?;
    actor.require("db:manage")?;
    Ok(actor)
}

fn short_sql(sql: &str) -> String {
    let compact: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(300).collect()
}

// ============================ 概览 / 会话 ============================

pub async fn overview(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<db_admin::DbOverview>, ApiError> {
    let _actor = require_db_admin(&state, &headers).await?;
    Ok(Json(db_admin::overview(&state.pool).await?))
}

pub async fn sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<db_admin::SessionInfo>>, ApiError> {
    let _actor = require_db_admin(&state, &headers).await?;
    Ok(Json(db_admin::list_sessions(&state.pool).await?))
}

pub async fn terminate_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(pid): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let ok = db_admin::terminate_session(&state.pool, pid).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.session_terminate",
        "db",
        &pid.to_string(),
        &format!("终止数据库会话 pid={pid}：{}", if ok { "已发送终止信号" } else { "会话不存在或已结束" }),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "ok": ok,
        "terminated": ok,
        "pid": pid,
        "message": if ok { "已终止该会话" } else { "会话不存在或已结束" }
    })))
}

// ============================ 数据表 ============================

pub async fn tables(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<db_admin::TableInfo>>, ApiError> {
    let _actor = require_db_admin(&state, &headers).await?;
    Ok(Json(db_admin::list_tables(&state.pool).await?))
}

pub async fn table_structure(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((schema, table)): Path<(String, String)>,
) -> Result<Json<db_admin::TableStructure>, ApiError> {
    let _actor = require_db_admin(&state, &headers).await?;
    Ok(Json(
        db_admin::table_structure(&state.pool, &schema, &table).await?,
    ))
}

#[derive(Deserialize)]
pub struct RowsQuery {
    page: Option<i64>,
    limit: Option<i64>,
    sort: Option<String>,
    order: Option<String>,
    q: Option<String>,
}

pub async fn table_rows(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((schema, table)): Path<(String, String)>,
    Query(query): Query<RowsQuery>,
) -> Result<Json<db_admin::RowsPage>, ApiError> {
    let _actor = require_db_admin(&state, &headers).await?;
    let page = db_admin::browse_rows(
        &state.pool,
        &schema,
        &table,
        query.page.unwrap_or(1),
        query.limit.unwrap_or(30),
        query.sort.as_deref(),
        query.order.as_deref(),
        query.q.as_deref(),
    )
    .await?;
    Ok(Json(page))
}

#[derive(Deserialize)]
pub struct ExportQuery {
    max_rows: Option<i64>,
}

pub async fn table_export(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((schema, table)): Path<(String, String)>,
    Query(query): Query<ExportQuery>,
) -> Result<Response, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let rows = db_admin::export_table(&state.pool, &schema, &table, query.max_rows).await?;
    let count = rows.len();
    let body = serde_json::to_string(&rows).map_err(|e| ApiError::internal(format!("导出序列化失败：{e}")))?;
    let filename = format!(
        "{}.{}.{}.json",
        db_admin::safe_filename_part(&schema),
        db_admin::safe_filename_part(&table),
        chrono::Utc::now().format("%Y%m%d%H%M%S")
    );
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.export",
        "db",
        &format!("{schema}.{table}"),
        &format!("导出表数据 {schema}.{table}：{count} 行（JSON）"),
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
    Ok(resp)
}

// ============================ 维护 ============================

#[derive(Deserialize)]
pub struct MaintenanceReq {
    action: String,
    schema: Option<String>,
    table: Option<String>,
}

pub async fn maintenance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<MaintenanceReq>,
) -> Result<Json<Value>, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let action = db_admin::parse_maintenance_action(&body.action)?;
    let message = db_admin::run_maintenance(
        &state.pool,
        action,
        body.schema.as_deref(),
        body.table.as_deref(),
    )
    .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.maintenance",
        "db",
        &body.action,
        &format!(
            "数据库维护：{message}{}",
            match (&body.schema, &body.table) {
                (Some(s), Some(t)) => format!("（{s}.{t}）"),
                _ => String::new(),
            }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true, "message": message })))
}

// ============================ SQL 执行 ============================

#[derive(Deserialize)]
pub struct QueryReq {
    sql: String,
    #[serde(default)]
    allow_write: bool,
}

pub async fn run_query(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<QueryReq>,
) -> Result<Json<db_admin::QueryOutcome>, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let sql_preview = short_sql(&body.sql);
    match db_admin::run_query(&state.pool, &body.sql, body.allow_write).await {
        Ok(outcome) => {
            audit::log(
                &state.pool,
                Some(actor.id),
                &actor.username,
                "db.query",
                "db",
                if body.allow_write { "write" } else { "read" },
                &format!(
                    "执行 SQL（{}）：{} → {}",
                    if body.allow_write { "允许写操作" } else { "只读" },
                    sql_preview,
                    outcome.message
                ),
                &audit::client_ip(&headers),
            )
            .await;
            Ok(Json(outcome))
        }
        Err(e) => {
            audit::log(
                &state.pool,
                Some(actor.id),
                &actor.username,
                "db.query_failed",
                "db",
                if body.allow_write { "write" } else { "read" },
                &format!("SQL 执行失败：{sql_preview} → {}", e.user_message()),
                &audit::client_ip(&headers),
            )
            .await;
            Err(e)
        }
    }
}


// ============================ 备份 / 恢复 ============================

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
        "user-panel-backup-{}.json",
        chrono::Utc::now().format("%Y%m%d%H%M%S")
    );
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.backup",
        "db",
        &database,
        &format!("导出整库备份：{table_count} 张表、{row_count} 行（JSON）"),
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
    Ok(resp)
}

#[derive(Deserialize)]
pub struct RestoreReq {
    content: String,
    #[serde(default)]
    format: Option<String>,
}

pub async fn restore(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RestoreReq>,
) -> Result<Json<db_admin::RestoreOutcome>, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let format_label = body.format.clone().unwrap_or_else(|| "auto".to_string());
    let outcome =
        match db_admin::restore_with_format(&state.pool, &body.content, body.format.as_deref())
            .await
        {
            Ok(o) => o,
            Err(e) => {
                audit::log(
                    &state.pool,
                    Some(actor.id),
                    &actor.username,
                    "db.restore_failed",
                    "db",
                    &format_label,
                    &format!("恢复备份失败：{}", e.user_message()),
                    &audit::client_ip(&headers),
                )
                .await;
                return Err(e);
            }
        };
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.restore",
        "db",
        &outcome.format,
        &format!("恢复备份（{}）：{}", outcome.format, outcome.message),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(outcome))
}
