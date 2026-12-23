use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{audit, auth, config, db_admin, error::ApiError, AppState};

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

// ============================ 自定义 PostgreSQL 对接（连接设置） ============================

#[derive(Serialize)]
pub struct SavedConnView {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub has_password: bool,
}

#[derive(Serialize)]
pub struct ConnectionInfo {
    pub source: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub config_file: String,
    pub ignore_saved: bool,
    pub saved: Option<SavedConnView>,
    pub can_auto_create_database: bool,
    pub note: String,
}

fn saved_view(cfg: &config::SavedDbConfig) -> SavedConnView {
    SavedConnView {
        host: cfg.host.clone(),
        port: cfg.port,
        database: cfg.database.clone(),
        user: cfg.user.clone(),
        has_password: cfg.has_password(),
    }
}

pub async fn get_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ConnectionInfo>, ApiError> {
    let _actor = require_db_admin(&state, &headers).await?;
    let cfg = &state.config;
    let opts = cfg
        .database_url
        .parse::<sqlx::postgres::PgConnectOptions>()
        .map_err(|e| ApiError::internal(format!("当前数据库连接串解析失败：{e}")))?;
    let database = opts.get_database().unwrap_or("user_panel").to_string();
    let saved = config::load_saved_db_config(&cfg.db_config_file).map(|s| saved_view(&s));
    Ok(Json(ConnectionInfo {
        source: cfg.db_source.clone(),
        host: opts.get_host().to_string(),
        port: opts.get_port(),
        database: database.clone(),
        user: opts.get_username().to_string(),
        config_file: cfg.db_config_file.clone(),
        ignore_saved: cfg.db_ignore_saved,
        saved,
        can_auto_create_database: config::can_auto_create_database(&database),
        note: "面板只会使用目标库（缺失时仅新建该库本身）并维护自己的表，不会修改或删除 PostgreSQL 服务器上任何已有数据库。保存自定义连接后需重启面板生效；重启时若配置无法连接，可删除配置文件（见 config_file）或设置 IGNORE_SAVED_DB=1 恢复。".to_string(),
    }))
}

#[derive(Deserialize)]
pub struct ConnReq {
    host: String,
    port: u16,
    database: String,
    user: String,
    #[serde(default)]
    password: String,
}

impl ConnReq {
    fn to_saved(&self) -> config::SavedDbConfig {
        config::SavedDbConfig {
            host: self.host.trim().to_string(),
            port: self.port,
            database: self.database.trim().to_string(),
            user: self.user.trim().to_string(),
            password: self.password.clone(),
        }
    }
}

#[derive(Serialize)]
pub struct ConnTestResult {
    pub ok: bool,
    pub database_exists: bool,
    pub can_create_database: bool,
    pub server_version: String,
    pub message: String,
}

/// 仅探测连接与查询版本信息，不创建/修改任何数据库或数据。
async fn probe_connection(
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    database: &str,
) -> Result<(String, String), sqlx::Error> {
    let url = config::build_database_url(host, port, user, password, database);
    let opts = url.parse::<sqlx::postgres::PgConnectOptions>()?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(6))
        .connect_with(opts)
        .await?;
    let row: (String, String) =
        sqlx::query_as("SELECT current_setting('server_version'), current_database()")
            .fetch_one(&pool)
            .await?;
    let _ = pool.close().await;
    Ok(row)
}

async fn probe_maintenance_ok(cfg: &config::SavedDbConfig) -> bool {
    for maintenance in ["postgres", "template1"] {
        let fut = probe_connection(
            &cfg.host,
            cfg.port,
            &cfg.user,
            &cfg.password,
            maintenance,
        );
        if let Ok(Ok(_)) = tokio::time::timeout(std::time::Duration::from_secs(6), fut).await {
            return true;
        }
    }
    false
}

pub async fn test_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ConnReq>,
) -> Result<Json<ConnTestResult>, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let cfg = body.to_saved();
    if let Err(e) = config::validate_saved_db_config(&cfg) {
        return Err(ApiError::bad_request(e));
    }
    let fut = probe_connection(
        &cfg.host,
        cfg.port,
        &cfg.user,
        &cfg.password,
        &cfg.database,
    );
    let result = match tokio::time::timeout(std::time::Duration::from_secs(8), fut).await {
        Err(_) => ConnTestResult {
            ok: false,
            database_exists: false,
            can_create_database: false,
            server_version: String::new(),
            message: format!(
                "连接超时（{}:{}），请检查主机、端口与防火墙",
                cfg.host, cfg.port
            ),
        },
        Ok(Ok((version, _db))) => ConnTestResult {
            ok: true,
            database_exists: true,
            can_create_database: false,
            server_version: version.clone(),
            message: format!(
                "连接成功：PostgreSQL {version}（数据库 {} 已存在；测试不会改动任何已有数据）",
                cfg.database
            ),
        },
        Ok(Err(err)) => {
            let missing_db =
                matches!(&err, sqlx::Error::Database(db) if db.code().as_deref() == Some("3D000"));
            if missing_db {
                // 目标库不存在：仅探测维护库可用性，绝不创建数据库
                let can_create = if config::can_auto_create_database(&cfg.database) {
                    probe_maintenance_ok(&cfg).await
                } else {
                    false
                };
                ConnTestResult {
                    ok: true,
                    database_exists: false,
                    can_create_database: can_create,
                    server_version: String::new(),
                    message: if can_create {
                        format!(
                            "服务器可连接，但数据库 '{}' 不存在；保存并重启后只会新建该库（不会改动任何已有数据库）",
                            cfg.database
                        )
                    } else {
                        format!(
                            "数据库 '{}' 不存在，且无法用当前凭据连接维护库（或库名属于保留名）；请先手动创建该库",
                            cfg.database
                        )
                    },
                }
            } else {
                let detail = match &err {
                    sqlx::Error::Database(db) => db.message().to_string(),
                    _ => err.to_string(),
                };
                ConnTestResult {
                    ok: false,
                    database_exists: false,
                    can_create_database: false,
                    server_version: String::new(),
                    message: format!("连接失败：{detail}"),
                }
            }
        }
    };
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.connection_test",
        "db",
        &format!("{}:{}/{}", cfg.host, cfg.port, cfg.database),
        &format!("测试自定义 PostgreSQL 连接：{}", result.message),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(result))
}

pub async fn save_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ConnReq>,
) -> Result<Json<Value>, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let cfg = body.to_saved();
    config::save_db_config(&state.config.db_config_file, &cfg)
        .map_err(|e| ApiError::bad_request(e))?;
    let target = format!("{}:{}/{}", cfg.host, cfg.port, cfg.database);
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.connection_save",
        "db",
        &target,
        &format!(
            "保存自定义 PostgreSQL 连接配置（用户 {}，{}；文件 {}；重启面板后生效，不会改动已有数据库）",
            cfg.user,
            if cfg.has_password() {
                "已设置密码"
            } else {
                "无密码"
            },
            state.config.db_config_file
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "ok": true,
        "removed": false,
        "message": format!(
            "已保存自定义 PostgreSQL 连接配置（{}）到 {}；重启面板后生效。不会改动服务器上任何已有数据库；重启后若连接失败，请删除该文件或设置 IGNORE_SAVED_DB=1",
            target, state.config.db_config_file
        )
    })))
}

pub async fn clear_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let actor = require_db_admin(&state, &headers).await?;
    let removed = config::clear_saved_db_config(&state.config.db_config_file)
        .map_err(|e| ApiError::bad_request(e))?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "db.connection_clear",
        "db",
        &state.config.db_config_file,
        &format!(
            "清除面板保存的自定义 PostgreSQL 连接配置（{}）",
            if removed {
                "已删除文件"
            } else {
                "文件不存在"
            }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "ok": true,
        "removed": removed,
        "message": if removed {
            "已清除自定义连接配置，重启面板后按环境变量 / 自动探测连接"
        } else {
            "没有已保存的自定义连接配置"
        }
    })))
}
