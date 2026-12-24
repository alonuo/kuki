//! PostgreSQL 数据库管理（仅 `db:manage` 管理员）：概览、数据表结构 / 数据浏览、SQL 执行、
//! 导出、维护（ANALYZE / VACUUM）与会话管理。
//!
//! 安全约定：
//! - 所有标识符（schema / 表 / 列）都经系统表校验存在后再用双引号转义拼接；
//! - 一次只允许执行一条 SQL 语句；只读模式仅允许 SELECT / WITH / VALUES / TABLE，并包成子查询限制 500 行；
//! - 语句带 statement_timeout（只读 8 秒、写操作 15 秒），写操作在事务内执行；
//! - 所有查询/维护/导出/终止会话都会写入审计日志。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Column, Executor, PgPool};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use crate::error::ApiError;

pub const MAX_QUERY_ROWS: usize = 500;
pub const MAX_EXPORT_ROWS: i64 = 20_000;
const MAX_SQL_LEN: usize = 20_000;

// ============================ 数据模型 ============================

#[derive(Debug, Clone, Serialize)]
pub struct DbOverview {
    pub server_version: String,
    pub database: String,
    pub database_bytes: i64,
    pub database_size: String,
    pub started_at: Option<DateTime<Utc>>,
    pub max_connections: i32,
    pub active_connections: i64,
    pub table_count: i64,
    pub own_pid: i32,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TableInfo {
    pub schema: String,
    pub name: String,
    pub row_estimate: i64,
    pub total_bytes: i64,
    pub total_size: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub max_length: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndexInfo {
    pub name: String,
    pub definition: String,
    pub is_primary: bool,
    pub is_unique: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableStructure {
    pub schema: String,
    pub table: String,
    pub columns: Vec<ColumnInfo>,
    pub primary_key: Vec<String>,
    pub indexes: Vec<IndexInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RowsPage {
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub rows: Vec<Value>,
    pub total: i64,
    pub page: i64,
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SessionInfo {
    pub pid: i32,
    pub usename: Option<String>,
    pub application_name: Option<String>,
    pub client: Option<String>,
    pub state: Option<String>,
    pub query: String,
    pub backend_start: Option<DateTime<Utc>>,
    pub state_change: Option<DateTime<Utc>>,
    pub is_self: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryOutcome {
    pub kind: String,
    pub columns: Vec<String>,
    pub rows: Vec<Value>,
    pub row_count: usize,
    pub affected_rows: i64,
    pub truncated: bool,
    pub message: String,
}

// ============================ 纯函数工具 ============================

/// 双引号转义标识符（长度 1-63、不含 NUL）。
pub fn quote_ident(ident: &str) -> Result<String, ApiError> {
    let t = ident.trim();
    if t.is_empty() || t.len() > 63 || t.contains('\0') {
        return Err(ApiError::bad_request("标识符名称不合法"));
    }
    Ok(format!("\"{}\"", t.replace('"', "\"\"")))
}

/// schema.table 形式的安全限定名。
pub fn qualified(schema: &str, table: &str) -> Result<String, ApiError> {
    Ok(format!("{}.{}", quote_ident(schema)?, quote_ident(table)?))
}

/// 去掉首尾空白与末尾分号（不改动字符串内部）。
pub fn strip_trailing_semicolon(sql: &str) -> &str {
    let mut s = sql.trim();
    while let Some(stripped) = s.strip_suffix(';') {
        s = stripped.trim_end();
    }
    s
}

fn find_dollar_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    // $tag$：空标签或 tag 以字母/下划线开头，后续仅字母数字下划线
    let n = bytes.len();
    let mut i = start + 1;
    if i < n && bytes[i] == b'$' {
        return Some(i);
    }
    if i >= n {
        return None;
    }
    let first = bytes[i] as char;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    while i < n {
        let c = bytes[i] as char;
        if c == '$' {
            return Some(i);
        }
        if !(c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        i += 1;
    }
    None
}

/// 扫描 SQL（跳过单引号字符串、双引号标识、dollar-quoted 字符串、-- 与 /* */ 注释），
/// 判断是否存在「分号之后仍有有效内容」→ 多条语句。
pub fn has_multiple_statements(sql: &str) -> bool {
    let bytes = sql.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut seen_semicolon = false;
    while i < n {
        let c = bytes[i];
        if c == b'-' && i + 1 < n && bytes[i + 1] == b'-' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(n);
            continue;
        }
        if c == b'\'' {
            // PostgreSQL 转义字符串 E'...' 中反斜杠可转义引号（\'），必须跳过转义后的字符
            let escape_string = i > 0
                && matches!(bytes[i - 1], b'E' | b'e')
                && (i < 2
                    || !(bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'_'));
            i += 1;
            while i < n {
                if escape_string && bytes[i] == b'\\' {
                    i = (i + 2).min(n);
                    continue;
                }
                if bytes[i] == b'\'' {
                    if i + 1 < n && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            if seen_semicolon {
                return true;
            }
            continue;
        }
        if c == b'"' {
            i += 1;
            while i < n {
                if bytes[i] == b'"' {
                    if i + 1 < n && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            if seen_semicolon {
                return true;
            }
            continue;
        }
        if c == b'$' {
            if let Some(tag_end) = find_dollar_tag_end(bytes, i) {
                let tag = &sql[i..=tag_end];
                if let Some(rel) = sql[tag_end + 1..].find(tag) {
                    i = tag_end + 1 + rel + tag.len();
                    if seen_semicolon {
                        return true;
                    }
                    continue;
                }
            }
        }
        if c == b';' {
            seen_semicolon = true;
            i += 1;
            continue;
        }
        if !c.is_ascii_whitespace() {
            if seen_semicolon {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// 首个 SQL 关键字（大写），跳过空白、注释与左括号。
pub fn first_keyword(sql: &str) -> String {
    let bytes = sql.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    loop {
        while i < n && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i + 1 < n && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(n);
            continue;
        }
        if i < n && bytes[i] == b'(' {
            i += 1;
            continue;
        }
        break;
    }
    let start = i;
    while i < n && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    sql[start..i].to_ascii_uppercase()
}

/// 只读模式允许的查询语句。
pub fn is_read_only_query(sql: &str) -> bool {
    matches!(
        first_keyword(sql).as_str(),
        "SELECT" | "WITH" | "VALUES" | "TABLE"
    )
}

/// 把任意只读查询包成「返回单行 JSON 数组」的语句（最多 max_rows 行）。
pub fn wrap_json_query(inner: &str, max_rows: usize) -> String {
    let inner = strip_trailing_semicolon(inner);
    format!(
        "SELECT COALESCE(json_agg(t), '[]'::json) FROM (SELECT * FROM ({inner}) AS __q LIMIT {max_rows}) AS t"
    )
}

/// 取出查询结果的列名（LIMIT 0，不取数据）。
pub fn wrap_columns_query(inner: &str) -> String {
    let inner = strip_trailing_semicolon(inner);
    format!("SELECT * FROM ({inner}) AS __q LIMIT 0")
}

/// 字节数转可读大小。
pub fn human_size(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = b;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{} {}", bytes, UNITS[0])
    } else {
        format!("{:.1} {}", val, UNITS[idx])
    }
}

/// 导出文件名安全化（仅保留字母数字、_、-、.）。
pub fn safe_filename_part(input: &str) -> String {
    input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn map_sql_error(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(db) => ApiError::bad_request(format!("SQL 执行失败：{}", db.message())),
        _ => ApiError::bad_request(format!("SQL 执行失败：{e}")),
    }
}

// ============================ 概览 / 会话 ============================

pub async fn overview(pool: &PgPool) -> Result<DbOverview, ApiError> {
    let (server_version,): (String,) =
        sqlx::query_as("SELECT current_setting('server_version')")
            .fetch_one(pool)
            .await?;
    let (database,): (String,) = sqlx::query_as("SELECT current_database()").fetch_one(pool).await?;
    let (database_bytes,): (i64,) =
        sqlx::query_as("SELECT pg_database_size(current_database())")
            .fetch_one(pool)
            .await?;
    let (started_at,): (Option<DateTime<Utc>>,) = sqlx::query_as("SELECT pg_postmaster_start_time()")
        .fetch_one(pool)
        .await?;
    let (max_connections,): (i32,) =
        sqlx::query_as("SELECT current_setting('max_connections')::int")
            .fetch_one(pool)
            .await?;
    let (active_connections,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database()",
    )
    .fetch_one(pool)
    .await?;
    let (table_count,): (i64,) = sqlx::query_as("SELECT count(*) FROM pg_stat_user_tables")
        .fetch_one(pool)
        .await?;
    let (own_pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()").fetch_one(pool).await?;
    Ok(DbOverview {
        server_version,
        database,
        database_bytes,
        database_size: human_size(database_bytes),
        started_at,
        max_connections,
        active_connections,
        table_count,
        own_pid,
    })
}

pub async fn list_sessions(pool: &PgPool) -> Result<Vec<SessionInfo>, ApiError> {
    let rows = sqlx::query_as::<_, SessionInfo>(
        "SELECT pid, usename, application_name, host(client_addr) AS client, state, \
         COALESCE(query, '') AS query, backend_start, state_change, \
         (pid = pg_backend_pid() OR application_name = current_setting('application_name')) AS is_self \
         FROM pg_stat_activity \
         WHERE datname = current_database() OR datname IS NULL \
         ORDER BY (pid = pg_backend_pid() OR application_name = current_setting('application_name')) DESC, state_change DESC NULLS LAST \
         LIMIT 100",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 终止指定会话（不允许终止面板自身连接池中的会话）。返回是否成功发送终止信号。
pub async fn terminate_session(pool: &PgPool, pid: i32) -> Result<bool, ApiError> {
    let (own_pid,): (i32,) = sqlx::query_as("SELECT pg_backend_pid()")
        .fetch_one(pool)
        .await?;
    if pid == own_pid {
        return Err(ApiError::bad_request("不能终止正在执行本次请求的数据库会话"));
    }
    let (same_app,): (bool,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM pg_stat_activity \
         WHERE pid = $1 AND application_name = current_setting('application_name'))",
    )
    .bind(pid)
    .fetch_one(pool)
    .await?;
    if same_app {
        return Err(ApiError::bad_request(
            "不能终止面板自身连接池中的会话（请在数据库侧或重启面板处理）",
        ));
    }
    let (ok,): (bool,) = sqlx::query_as("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .fetch_one(pool)
        .await?;
    Ok(ok)
}

// ============================ 数据表 ============================

pub async fn list_tables(pool: &PgPool) -> Result<Vec<TableInfo>, ApiError> {
    let rows = sqlx::query_as::<_, TableInfo>(
        "SELECT n.nspname AS schema, c.relname AS name, \
         COALESCE(s.n_live_tup, GREATEST(c.reltuples, 0)::bigint) AS row_estimate, \
         pg_total_relation_size(c.oid) AS total_bytes, \
         pg_size_pretty(pg_total_relation_size(c.oid)) AS total_size \
         FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         LEFT JOIN pg_stat_user_tables s ON s.relid = c.oid \
         WHERE c.relkind IN ('r', 'p') \
           AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
           AND n.nspname NOT LIKE 'pg_toast%' AND n.nspname NOT LIKE 'pg_temp%' \
         ORDER BY n.nspname, c.relname",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn table_exists(pool: &PgPool, schema: &str, table: &str) -> Result<bool, ApiError> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p')",
    )
    .bind(schema)
    .bind(table)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

pub async fn table_columns(pool: &PgPool, schema: &str, table: &str) -> Result<Vec<String>, ApiError> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT column_name FROM information_schema.columns \
         WHERE table_schema = $1 AND table_name = $2 ORDER BY ordinal_position",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(c,)| c).collect())
}

pub async fn table_structure(
    pool: &PgPool,
    schema: &str,
    table: &str,
) -> Result<TableStructure, ApiError> {
    if !table_exists(pool, schema, table).await? {
        return Err(ApiError::not_found("数据表不存在"));
    }
    let raw_cols: Vec<(String, String, String, Option<String>, Option<i32>)> = sqlx::query_as(
        "SELECT column_name, data_type, is_nullable, column_default, character_maximum_length \
         FROM information_schema.columns \
         WHERE table_schema = $1 AND table_name = $2 ORDER BY ordinal_position",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await?;
    let columns: Vec<ColumnInfo> = raw_cols
        .into_iter()
        .map(|(name, data_type, is_nullable, default_value, max_length)| ColumnInfo {
            name,
            data_type,
            nullable: is_nullable.eq_ignore_ascii_case("YES"),
            default_value,
            max_length,
        })
        .collect();

    let pk_rows: Vec<(String,)> = sqlx::query_as(
        "SELECT a.attname FROM pg_index i \
         JOIN pg_class c ON c.oid = i.indrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY(i.indkey) \
         WHERE i.indisprimary AND n.nspname = $1 AND c.relname = $2 ORDER BY a.attnum",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await?;
    let primary_key: Vec<String> = pk_rows.into_iter().map(|(c,)| c).collect();

    let idx_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = $1 AND tablename = $2 ORDER BY indexname",
    )
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await?;
    let indexes: Vec<IndexInfo> = idx_rows
        .into_iter()
        .map(|(name, definition)| {
            let upper = definition.to_ascii_uppercase();
            IndexInfo {
                is_primary: upper.contains("PRIMARY KEY"),
                is_unique: upper.contains("UNIQUE"),
                name,
                definition,
            }
        })
        .collect();

    Ok(TableStructure {
        schema: schema.to_string(),
        table: table.to_string(),
        columns,
        primary_key,
        indexes,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn browse_rows(
    pool: &PgPool,
    schema: &str,
    table: &str,
    page: i64,
    limit: i64,
    sort: Option<&str>,
    order: Option<&str>,
    q: Option<&str>,
) -> Result<RowsPage, ApiError> {
    if !table_exists(pool, schema, table).await? {
        return Err(ApiError::not_found("数据表不存在"));
    }
    let columns = table_columns(pool, schema, table).await?;
    let qt = qualified(schema, table)?;
    let page = page.max(1);
    let limit = limit.clamp(1, 100);
    let offset = (page - 1) * limit;

    let sort_col = match sort.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(s) => {
            if !columns.iter().any(|c| c == s) {
                return Err(ApiError::bad_request("排序字段不存在"));
            }
            Some(quote_ident(s)?)
        }
        None => None,
    };
    let order_sql = match sort_col {
        Some(col) => {
            let dir = match order.map(|o| o.trim().to_ascii_lowercase()).as_deref() {
                Some("desc") => "DESC",
                _ => "ASC",
            };
            format!(" ORDER BY {col} {dir}")
        }
        None => String::new(),
    };

    let search = q.map(|s| s.trim()).filter(|s| !s.is_empty());
    let mut where_sql = String::new();
    if let Some(term) = search {
        let conds: Vec<String> = columns
            .iter()
            .take(30)
            .filter_map(|c| quote_ident(c).ok())
            .map(|c| format!("{c}::text ILIKE $1"))
            .collect();
        if !conds.is_empty() {
            where_sql = format!(" WHERE ({})", conds.join(" OR "));
        }
        let _ = term;
    }
    let has_search = !where_sql.is_empty();

    let count_sql = format!("SELECT count(*) FROM {qt}{where_sql}");
    let total: i64 = if has_search {
        let pattern = format!("%{}%", search.unwrap_or_default());
        let (n,): (i64,) = sqlx::query_as(&count_sql)
            .bind(&pattern)
            .fetch_one(pool)
            .await
            .map_err(map_sql_error)?;
        n
    } else {
        let (n,): (i64,) = sqlx::query_as(&count_sql)
            .fetch_one(pool)
            .await
            .map_err(map_sql_error)?;
        n
    };

    let data_sql = format!(
        "SELECT COALESCE(json_agg(t), '[]'::json) FROM (SELECT * FROM {qt}{where_sql}{order_sql} LIMIT {limit} OFFSET {offset}) AS t"
    );
    let val: Value = if has_search {
        let pattern = format!("%{}%", search.unwrap_or_default());
        sqlx::query_scalar(&data_sql)
            .bind(&pattern)
            .fetch_one(pool)
            .await
            .map_err(map_sql_error)?
    } else {
        sqlx::query_scalar(&data_sql)
            .fetch_one(pool)
            .await
            .map_err(map_sql_error)?
    };
    let rows = val.as_array().cloned().unwrap_or_default();

    Ok(RowsPage {
        schema: schema.to_string(),
        table: table.to_string(),
        columns,
        rows,
        total,
        page,
        limit,
    })
}

/// 导出整表数据为 JSON 行数组（最多 MAX_EXPORT_ROWS 行，分批拉取）。
pub async fn export_table(
    pool: &PgPool,
    schema: &str,
    table: &str,
    max_rows: Option<i64>,
) -> Result<Vec<Value>, ApiError> {
    if !table_exists(pool, schema, table).await? {
        return Err(ApiError::not_found("数据表不存在"));
    }
    let limit_total = max_rows.unwrap_or(MAX_EXPORT_ROWS).clamp(1, MAX_EXPORT_ROWS);
    let qt = qualified(schema, table)?;
    const BATCH: i64 = 1000;
    let mut out: Vec<Value> = Vec::new();
    let mut offset: i64 = 0;
    while (out.len() as i64) < limit_total {
        let take = BATCH.min(limit_total - out.len() as i64);
        let sql = format!(
            "SELECT COALESCE(json_agg(t), '[]'::json) FROM (SELECT * FROM {qt} LIMIT {take} OFFSET {offset}) AS t"
        );
        let val: Value = sqlx::query_scalar(&sql).fetch_one(pool).await.map_err(map_sql_error)?;
        let arr = val.as_array().cloned().unwrap_or_default();
        let n = arr.len();
        out.extend(arr);
        offset += n as i64;
        if (n as i64) < take {
            break;
        }
    }
    Ok(out)
}

// ============================ 维护 ============================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaintenanceAction {
    AnalyzeAll,
    AnalyzeTable,
    VacuumAnalyzeTable,
}

pub fn parse_maintenance_action(raw: &str) -> Result<MaintenanceAction, ApiError> {
    match raw.trim() {
        "analyze_all" => Ok(MaintenanceAction::AnalyzeAll),
        "analyze_table" => Ok(MaintenanceAction::AnalyzeTable),
        "vacuum_analyze_table" => Ok(MaintenanceAction::VacuumAnalyzeTable),
        _ => Err(ApiError::bad_request(
            "维护动作仅支持 analyze_all / analyze_table / vacuum_analyze_table",
        )),
    }
}

/// 执行维护操作（VACUUM / ANALYZE 不能在事务中执行，直接通过连接池 autocommit 执行）。
pub async fn run_maintenance(
    pool: &PgPool,
    action: MaintenanceAction,
    schema: Option<&str>,
    table: Option<&str>,
) -> Result<String, ApiError> {
    match action {
        MaintenanceAction::AnalyzeAll => {
            sqlx::query("ANALYZE").execute(pool).await.map_err(map_sql_error)?;
            Ok("已对当前数据库执行 ANALYZE（更新统计信息）".to_string())
        }
        MaintenanceAction::AnalyzeTable | MaintenanceAction::VacuumAnalyzeTable => {
            let schema = schema
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::bad_request("缺少 schema"))?;
            let table = table
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::bad_request("缺少表名"))?;
            if !table_exists(pool, schema, table).await? {
                return Err(ApiError::not_found("数据表不存在"));
            }
            let qt = qualified(schema, table)?;
            match action {
                MaintenanceAction::AnalyzeTable => {
                    sqlx::query(&format!("ANALYZE {qt}"))
                        .execute(pool)
                        .await
                        .map_err(map_sql_error)?;
                    Ok(format!("已对 {schema}.{table} 执行 ANALYZE"))
                }
                _ => {
                    sqlx::query(&format!("VACUUM (ANALYZE) {qt}"))
                        .execute(pool)
                        .await
                        .map_err(map_sql_error)?;
                    Ok(format!("已对 {schema}.{table} 执行 VACUUM (ANALYZE)"))
                }
            }
        }
    }
}

// ============================ SQL 执行 ============================

pub async fn run_query(pool: &PgPool, sql: &str, allow_write: bool) -> Result<QueryOutcome, ApiError> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("SQL 不能为空"));
    }
    if trimmed.len() > MAX_SQL_LEN {
        return Err(ApiError::bad_request("SQL 过长（最多 20000 字符）"));
    }
    if has_multiple_statements(trimmed) {
        return Err(ApiError::bad_request("一次只能执行一条 SQL 语句"));
    }
    let inner = strip_trailing_semicolon(trimmed);
    if inner.is_empty() {
        return Err(ApiError::bad_request("SQL 不能为空"));
    }
    let is_query = is_read_only_query(inner);
    if !is_query && !allow_write {
        return Err(ApiError::bad_request(
            "只读模式下仅允许 SELECT / WITH / VALUES / TABLE 查询；执行写操作或 DDL 请勾选「允许写操作」",
        ));
    }

    if is_query {
        let mut tx = pool.begin().await?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '8000'")
            .execute(&mut *tx)
            .await?;
        let cols_sql = wrap_columns_query(inner);
        let described = (&mut *tx).describe(&cols_sql).await.map_err(map_sql_error)?;
        let columns: Vec<String> = described
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();
        let wrapped = wrap_json_query(inner, MAX_QUERY_ROWS);
        let val: Value = sqlx::query_scalar(&wrapped)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sql_error)?;
        let _ = tx.rollback().await;
        let rows = val.as_array().cloned().unwrap_or_default();
        let row_count = rows.len();
        let truncated = row_count >= MAX_QUERY_ROWS;
        Ok(QueryOutcome {
            kind: "rows".to_string(),
            columns,
            rows,
            row_count,
            affected_rows: 0,
            truncated,
            message: format!(
                "查询成功，返回 {row_count} 行{}",
                if truncated { "（已截断为最多 500 行）" } else { "" }
            ),
        })
    } else {
        let mut tx = pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '15000'")
            .execute(&mut *tx)
            .await?;
        let res = sqlx::query(inner)
            .execute(&mut *tx)
            .await
            .map_err(map_sql_error)?;
        tx.commit().await.map_err(map_sql_error)?;
        let affected = res.rows_affected() as i64;
        Ok(QueryOutcome {
            kind: "affected".to_string(),
            columns: Vec::new(),
            rows: Vec::new(),
            row_count: 0,
            affected_rows: affected,
            truncated: false,
            message: format!("执行成功，影响 {affected} 行"),
        })
    }
}

// ============================ 备份 / 恢复 ============================

pub const BACKUP_FORMAT: &str = "kuki-backup";
pub const BACKUP_VERSION: u32 = 1;
/// 旧名 muvisle / yunmu / user-panel 时期的备份格式标识（仅恢复时兼容识别）。
const BACKUP_FORMAT_LEGACY_MUVISLE: &str = "muvisle-backup";
const BACKUP_FORMAT_LEGACY_YUNMU: &str = "yunmu-backup";
const BACKUP_FORMAT_LEGACY_USER_PANEL: &str = "user-panel-backup";
const MAX_RESTORE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupTable {
    pub schema: String,
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
    pub format: String,
    pub version: u32,
    pub app: String,
    pub created_at: DateTime<Utc>,
    pub database: String,
    pub tables: Vec<BackupTable>,
}

/// 将整库备份写入指定目录（权限尽量收紧为 0700/0600），返回文件路径。
/// 备份包含密码哈希、CK 密文等敏感信息，调用方不得把文件内容写回响应或日志。
pub fn write_backup_file(dir: &Path, prefix: &str, backup: &BackupFile) -> Result<PathBuf, ApiError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| ApiError::internal(format!("创建备份目录失败：{e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let filename = format!("{}-{}.json", prefix, Utc::now().timestamp_millis());
    let path = dir.join(filename);
    let data = serde_json::to_vec(backup)
        .map_err(|e| ApiError::internal(format!("序列化备份失败：{e}")))?;
    std::fs::write(&path, data).map_err(|e| ApiError::internal(format!("写入备份文件失败：{e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(path)
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreOutcome {
    pub ok: bool,
    pub format: String,
    pub tables: usize,
    pub rows: usize,
    pub message: String,
}

/// 按外键依赖对表排序：被引用表（父表）在前，引用方（子表）在后；存在环时把剩余表按原顺序追加。
pub fn order_tables_by_dependency(
    tables: &[(String, String)],
    fks: &[((String, String), (String, String))],
) -> Vec<(String, String)> {
    let index: HashMap<(String, String), usize> = tables
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, t)| (t, i))
        .collect();
    let n = tables.len();
    let mut indegree = vec![0usize; n];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (child, parent) in fks {
        if let (Some(&p), Some(&c)) = (index.get(parent), index.get(child)) {
            if p != c {
                children[p].push(c);
                indegree[c] += 1;
            }
        }
    }
    let mut ready: VecDeque<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
    let mut ordered: Vec<usize> = Vec::with_capacity(n);
    while let Some(i) = ready.pop_front() {
        ordered.push(i);
        for &c in &children[i] {
            indegree[c] -= 1;
            if indegree[c] == 0 {
                ready.push_back(c);
            }
        }
    }
    if ordered.len() < n {
        let mut seen = vec![false; n];
        for &i in &ordered {
            seen[i] = true;
        }
        for i in 0..n {
            if !seen[i] {
                ordered.push(i);
            }
        }
    }
    ordered.into_iter().map(|i| tables[i].clone()).collect()
}

async fn table_dependency_edges(
    pool: &PgPool,
) -> Result<Vec<((String, String), (String, String))>, ApiError> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT n.nspname, c.relname, rn.nspname, rc.relname \
         FROM pg_constraint con \
         JOIN pg_class c ON c.oid = con.conrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_class rc ON rc.oid = con.confrelid \
         JOIN pg_namespace rn ON rn.oid = rc.relnamespace \
         WHERE con.contype = 'f'",
    )
    .fetch_all(pool)
    .await
    .map_err(map_sql_error)?;
    Ok(rows
        .into_iter()
        .map(|(cs, ct, ps, pt)| ((cs, ct), (ps, pt)))
        .collect())
}

/// 导出整库 JSON 备份（所有用户表，按外键依赖排序；含列名与全部行数据）。
pub async fn create_backup(pool: &PgPool) -> Result<BackupFile, ApiError> {
    let (database,): (String,) = sqlx::query_as("SELECT current_database()")
        .fetch_one(pool)
        .await?;
    let raw_tables: Vec<(String, String)> = sqlx::query_as(
        "SELECT n.nspname, c.relname \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r', 'p') \
           AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
          AND n.nspname NOT LIKE 'pg_toast%' AND n.nspname NOT LIKE 'pg_temp%' \
          AND c.relname <> '_sqlx_migrations' \
         ORDER BY n.nspname, c.relname",
    )
    .fetch_all(pool)
    .await
    .map_err(map_sql_error)?;
    let fks = table_dependency_edges(pool).await?;
    let ordered = order_tables_by_dependency(&raw_tables, &fks);
    let mut tables = Vec::with_capacity(ordered.len());
    for (schema, name) in ordered {
        let columns = table_columns(pool, &schema, &name).await?;
        let qt = qualified(&schema, &name)?;
        let sql =
            format!("SELECT COALESCE(json_agg(t), '[]'::json) FROM (SELECT * FROM {qt}) AS t");
        let val: Value = sqlx::query_scalar(&sql)
            .fetch_one(pool)
            .await
            .map_err(map_sql_error)?;
        let rows = val.as_array().cloned().unwrap_or_default();
        tables.push(BackupTable {
            schema,
            name,
            columns,
            rows,
        });
    }
    Ok(BackupFile {
        format: BACKUP_FORMAT.to_string(),
        version: BACKUP_VERSION,
        app: "kuki".to_string(),
        created_at: Utc::now(),
        database,
        tables,
    })
}

/// 按格式恢复：`format` 为 auto / json / sql（auto 时内容以 `{` 开头视为 JSON 备份）。
pub async fn restore_with_format(
    pool: &PgPool,
    content: &str,
    format: Option<&str>,
) -> Result<RestoreOutcome, ApiError> {
    if content.trim().is_empty() {
        return Err(ApiError::bad_request("恢复内容为空"));
    }
    if content.len() > MAX_RESTORE_BYTES {
        return Err(ApiError::bad_request("恢复内容过大（最多 64 MB）"));
    }
    let fmt = format.unwrap_or("auto").trim().to_ascii_lowercase();
    let is_json = match fmt.as_str() {
        "json" => true,
        "sql" => false,
        "auto" | "" => content.trim_start().starts_with('{'),
        _ => return Err(ApiError::bad_request("format 仅支持 auto / json / sql")),
    };
    if is_json {
        restore_backup_json(pool, content).await
    } else {
        restore_sql(pool, content).await
    }
}

/// 从面板 / CLI 导出的 JSON 备份恢复：事务内按「子表→父表」清空、按「父表→子表」插入，并修正序列。
pub async fn restore_backup_json(pool: &PgPool, content: &str) -> Result<RestoreOutcome, ApiError> {
    let backup: BackupFile = serde_json::from_str(content).map_err(|e| {
        ApiError::bad_request(format!("备份文件解析失败（需要面板导出的 JSON 备份）：{e}"))
    })?;
    if backup.format != BACKUP_FORMAT
        && backup.format != BACKUP_FORMAT_LEGACY_MUVISLE
        && backup.format != BACKUP_FORMAT_LEGACY_YUNMU
        && backup.format != BACKUP_FORMAT_LEGACY_USER_PANEL
    {
        return Err(ApiError::bad_request(format!(
            "不是 kuki 备份文件（format={}）",
            backup.format
        )));
    }
    if backup.version != BACKUP_VERSION {
        return Err(ApiError::bad_request(format!(
            "不支持的备份版本 {}（当前支持版本 {}）",
            backup.version, BACKUP_VERSION
        )));
    }

    // 只恢复目标库中存在对应表的数据；按「备份列 ∩ 当前列」显式列插入（兼容旧备份缺少新增列，新列走默认值）
    let mut targets: Vec<(BackupTable, Vec<String>)> = Vec::new();
    for t in backup.tables {
        if t.name == "_sqlx_migrations" {
            continue;
        }
        if quote_ident(&t.schema).is_err() || quote_ident(&t.name).is_err() {
            return Err(ApiError::bad_request("备份中包含不合法的表名"));
        }
        if table_exists(pool, &t.schema, &t.name).await? {
            let current_cols = table_columns(pool, &t.schema, &t.name).await?;
            let backup_cols: Vec<String> = if t.columns.is_empty() {
                t.rows
                    .first()
                    .and_then(|r| r.as_object())
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default()
            } else {
                t.columns.clone()
            };
            let cols: Vec<String> = current_cols
                .into_iter()
                .filter(|c| backup_cols.iter().any(|b| b == c))
                .collect();
            if cols.is_empty() {
                tracing::warn!(
                    "恢复备份：表 {}.{} 没有可恢复的公共列，已跳过",
                    t.schema,
                    t.name
                );
                continue;
            }
            targets.push((t, cols));
        } else {
            tracing::warn!("恢复备份：目标库缺少表 {}.{}，已跳过", t.schema, t.name);
        }
    }

    if targets.is_empty() {
        return Err(ApiError::bad_request(
            "备份中没有可恢复的表（目标数据库缺少对应表结构）",
        ));
    }

    let mut rows_total = 0usize;
    // 全库恢复语义：清空目标库中所有用户表（排除 _sqlx_migrations），包括备份中不存在的新表，
    // 避免新表旧数据残留或被外键级联静默清空；删除顺序按当前库外键依赖的逆序（子表先删）。
    let raw_current: Vec<(String, String)> = sqlx::query_as(
        "SELECT n.nspname, c.relname \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r', 'p') \
           AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
           AND n.nspname NOT LIKE 'pg_toast%' AND n.nspname NOT LIKE 'pg_temp%' \
           AND c.relname <> '_sqlx_migrations' \
         ORDER BY n.nspname, c.relname",
    )
    .fetch_all(pool)
    .await
    .map_err(map_sql_error)?;
    let current_fks = table_dependency_edges(pool).await?;
    let ordered_current = order_tables_by_dependency(&raw_current, &current_fks);

    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '120000'")
        .execute(&mut *tx)
        .await?;
    // 1) 清空目标库全部用户表：按当前库依赖逆序（子表先删），避免外键约束冲突
    for (schema, table) in ordered_current.iter().rev() {
        let qt = qualified(schema, table)?;
        sqlx::query(&format!("DELETE FROM {qt}"))
            .execute(&mut *tx)
            .await
            .map_err(map_sql_error)?;
    }
    // 2) 按备份正序（父表先插）写入数据
    for (t, cols) in targets.iter() {
        if t.rows.is_empty() {
            continue;
        }
        let qt = qualified(&t.schema, &t.name)?;
        let filtered: Vec<Value> = t
            .rows
            .iter()
            .map(|row| {
                let mut obj = serde_json::Map::new();
                if let Some(map) = row.as_object() {
                    for col in cols {
                        if let Some(v) = map.get(col) {
                            obj.insert(col.clone(), v.clone());
                        }
                    }
                }
                Value::Object(obj)
            })
            .collect();
        let mut quoted_cols: Vec<String> = Vec::with_capacity(cols.len());
        for c in cols {
            quoted_cols.push(quote_ident(c)?);
        }
        let col_list = quoted_cols.join(", ");
        let payload = Value::Array(filtered);
        let sql = format!(
            "INSERT INTO {qt} ({col_list}) SELECT {col_list} FROM jsonb_populate_recordset(NULL::{qt}, $1::jsonb)"
        );
        sqlx::query(&sql)
            .bind(&payload)
            .execute(&mut *tx)
            .await
            .map_err(map_sql_error)?;
        rows_total += t.rows.len();
    }
    tx.commit().await.map_err(map_sql_error)?;

    // 3) 提交后修正每张表的自增序列（仅对拥有 serial / identity 序列的列）
    for (t, _) in targets.iter() {
        reset_sequences(pool, &t.schema, &t.name).await;
    }

    let tables_count = targets.len();
    Ok(RestoreOutcome {
        ok: true,
        format: "json".to_string(),
        tables: tables_count,
        rows: rows_total,
        message: format!(
            "已从 JSON 备份恢复 {tables_count} 张表、{rows_total} 行数据（原有数据已覆盖，自增序列已修正）"
        ),
    })
}

/// 把指定表的所有自增序列重置到「当前最大值 + 1」，避免恢复后插入主键冲突。
async fn reset_sequences(pool: &PgPool, schema: &str, table: &str) {
    let qt = match qualified(schema, table) {
        Ok(v) => v,
        Err(_) => return,
    };
    let cols = match table_columns(pool, schema, table).await {
        Ok(c) => c,
        Err(_) => return,
    };
    for col in cols {
        let seq: Option<String> = match sqlx::query_scalar("SELECT pg_get_serial_sequence($1, $2)")
            .bind(&qt)
            .bind(&col)
            .fetch_one(pool)
            .await
        {
            Ok(v) => v,
            Err(_) => continue,
        };
        let Some(seq) = seq else { continue };
        let col_ident = match quote_ident(&col) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let sql = format!(
            "SELECT setval($1::regclass, COALESCE((SELECT MAX({col_ident}) FROM {qt}), 0) + 1, false)"
        );
        if let Err(e) = sqlx::query(&sql).bind(&seq).execute(pool).await {
            tracing::warn!("恢复后修正序列失败 {schema}.{table}.{col}：{e}");
        }
    }
}

/// 执行 SQL 文件（支持多条语句；pg_dump 需使用 --inserts / --column-inserts 纯 SQL 格式）。
pub async fn restore_sql(pool: &PgPool, content: &str) -> Result<RestoreOutcome, ApiError> {
    let sql = content.trim();
    if sql.is_empty() {
        return Err(ApiError::bad_request("SQL 文件为空"));
    }
    if let Err(e) = sqlx::raw_sql(sql).execute(pool).await {
        let detail = match &e {
            sqlx::Error::Database(db) => db.message().to_string(),
            _ => e.to_string(),
        };
        return Err(ApiError::bad_request(format!(
            "SQL 恢复失败：{detail}（提示：pg_dump 默认的 COPY ... FROM stdin 文本格式不可直接执行，请改用 --inserts 或 --column-inserts；也可以使用面板导出的 JSON 备份）"
        )));
    }
    Ok(RestoreOutcome {
        ok: true,
        format: "sql".to_string(),
        tables: 0,
        rows: 0,
        message: "已执行 SQL 文件（表与行数取决于文件内容；建议先用面板导出 JSON 备份留底）".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_quoting() {
        assert_eq!(quote_ident("users").unwrap(), "\"users\"");
        assert_eq!(quote_ident("we\"ird").unwrap(), "\"we\"\"ird\"");
        assert!(quote_ident("").is_err());
        assert!(quote_ident(&"x".repeat(64)).is_err());
        assert_eq!(qualified("public", "users").unwrap(), "\"public\".\"users\"");
    }

    #[test]
    fn semicolon_stripping_and_multi_statement_detection() {
        assert_eq!(strip_trailing_semicolon("SELECT 1;  "), "SELECT 1");
        assert_eq!(strip_trailing_semicolon("SELECT 1;;"), "SELECT 1");
        assert!(!has_multiple_statements("SELECT 1"));
        assert!(!has_multiple_statements("SELECT 1;"));
        assert!(!has_multiple_statements("SELECT 1;  -- comment\n"));
        assert!(!has_multiple_statements("SELECT 'a;b' AS x"));
        assert!(!has_multiple_statements("SELECT \"a;b\" FROM t"));
        assert!(!has_multiple_statements("SELECT $$a;b$$"));
        assert!(!has_multiple_statements("SELECT $tag$a;b$tag$"));
        assert!(!has_multiple_statements("SELECT 1 /* ; */"));
        assert!(has_multiple_statements("SELECT 1; SELECT 2"));
        assert!(has_multiple_statements("SELECT 1; DROP TABLE users"));
        assert!(has_multiple_statements("SELECT 1; -- c\nSELECT 2"));
        assert!(has_multiple_statements("SELECT 'x''y;z'; SELECT 1"));
        assert!(has_multiple_statements("SELECT $1; SELECT 2"));
    }

    #[test]
    fn first_keyword_and_read_only_detection() {
        assert_eq!(first_keyword("  select 1"), "SELECT");
        assert_eq!(first_keyword("-- c\n/* x */\nWITH a AS (SELECT 1) SELECT * FROM a"), "WITH");
        assert_eq!(first_keyword("(SELECT 1) UNION (SELECT 2)"), "SELECT");
        assert_eq!(first_keyword("DELETE FROM t"), "DELETE");
        assert_eq!(first_keyword("   "), "");
        assert!(is_read_only_query("SELECT 1"));
        assert!(is_read_only_query("with x as (select 1) select * from x"));
        assert!(is_read_only_query("VALUES (1, 2)"));
        assert!(is_read_only_query("TABLE users"));
        assert!(!is_read_only_query("INSERT INTO t VALUES (1)"));
        assert!(!is_read_only_query("UPDATE users SET email = 'x'"));
        assert!(!is_read_only_query("DROP TABLE t"));
        assert!(!is_read_only_query("SHOW server_version"));
        assert!(!is_read_only_query(""));
    }

    #[test]
    fn wrap_queries() {
        assert_eq!(
            wrap_json_query("SELECT 1;", 500),
            "SELECT COALESCE(json_agg(t), '[]'::json) FROM (SELECT * FROM (SELECT 1) AS __q LIMIT 500) AS t"
        );
        assert_eq!(
            wrap_columns_query("SELECT 1 AS a"),
            "SELECT * FROM (SELECT 1 AS a) AS __q LIMIT 0"
        );
    }

    #[test]
    fn size_and_filename_helpers() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(safe_filename_part("public.users"), "public.users");
        assert_eq!(safe_filename_part("a/b c"), "a_b_c");
    }

    #[test]
    fn maintenance_actions_parsed() {
        assert_eq!(
            parse_maintenance_action("analyze_all").unwrap(),
            MaintenanceAction::AnalyzeAll
        );
        assert_eq!(
            parse_maintenance_action(" vacuum_analyze_table ").unwrap(),
            MaintenanceAction::VacuumAnalyzeTable
        );
        assert!(parse_maintenance_action("drop_all").is_err());
    }

    #[test]
    fn dependency_ordering_puts_parents_first() {
        let t = |s: &str, n: &str| (s.to_string(), n.to_string());
        let tables = vec![
            t("public", "user_roles"),
            t("public", "users"),
            t("public", "roles"),
            t("public", "audit_logs"),
        ];
        let fks = vec![
            (t("public", "user_roles"), t("public", "users")),
            (t("public", "user_roles"), t("public", "roles")),
            (t("public", "audit_logs"), t("public", "users")),
        ];
        let ordered = order_tables_by_dependency(&tables, &fks);
        let pos = |name: &str| {
            ordered
                .iter()
                .position(|(_, n)| n == name)
                .unwrap_or(usize::MAX)
        };
        assert!(pos("users") < pos("user_roles"));
        assert!(pos("roles") < pos("user_roles"));
        assert!(pos("users") < pos("audit_logs"));
        assert_eq!(ordered.len(), 4);
        // 循环依赖：不丢表
        let cyc = vec![t("public", "a"), t("public", "b")];
        let cyc_fks = vec![
            (t("public", "a"), t("public", "b")),
            (t("public", "b"), t("public", "a")),
        ];
        assert_eq!(order_tables_by_dependency(&cyc, &cyc_fks).len(), 2);
    }
}
