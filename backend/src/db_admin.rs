//! PostgreSQL 数据库管理（仅 `db:manage` 管理员）：概览、数据表结构 / 数据浏览、SQL 执行、
//! 导出、维护（ANALYZE / VACUUM）与会话管理。
//!
//! 安全约定：
//! - 所有标识符（schema / 表 / 列）都经系统表校验存在后再用双引号转义拼接；
//! - 一次只允许执行一条 SQL 语句；只读模式仅允许 SELECT / WITH / VALUES / TABLE，并包成子查询限制 500 行；
//! - 语句带 statement_timeout（只读 8 秒、写操作 15 秒），写操作在事务内执行；
//! - 所有查询/维护/导出/终止会话都会写入审计日志。

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{Column, Executor, PgPool};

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
            i += 1;
            while i < n {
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
}
