//! STRM 播放对接与播放记录：
//! - 用户播放密钥（`users.play_key`）→ 免登录播放地址 `/api/play/u/{play_key}/strm/{strm_file_id}`
//! - STRM 记录 ↔ 资源库（`media_resources`）匹配：取得该 STRM 对应的资源分享链接
//! - 使用用户自己的网盘 CK：复用已有副本或自动转存分享链接，再换取直链做 302 播放
//! - 播放记录写入 `play_records`：用户改名同步用户名、删除用户级联删除记录
//! - 以上操作只读写数据库与网盘接口，**绝不修改或删除磁盘上的 `.strm` 文件**

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;

use crate::error::ApiError;

pub const RECORD_DEFAULT_LIMIT: i64 = 50;
pub const RECORD_MAX_LIMIT: i64 = 200;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PlayRecordDto {
    pub id: i64,
    pub user_id: i64,
    pub username: String,
    pub media_id: Option<i64>,
    pub strm_file_id: Option<i64>,
    pub title: String,
    pub provider: String,
    pub client: String,
    pub status: String,
    pub detail: String,
    pub ip: String,
    pub user_agent: String,
    pub played_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StrmPlayItem {
    pub strm_file_id: i64,
    pub job_id: i64,
    pub job_name: String,
    pub provider: String,
    pub title: String,
    pub remote_name: String,
    pub local_rel_path: String,
    pub media_id: Option<i64>,
    pub media_title: Option<String>,
    pub playback_url: String,
    pub matched: bool,
}

/// 根据 User-Agent 粗略识别播放器客户端（用于播放记录展示）。
pub fn classify_client(user_agent: &str) -> String {
    let ua = user_agent.to_ascii_lowercase();
    if ua.contains("infuse") {
        "Infuse".to_string()
    } else if ua.contains("senplayer") {
        "SenPlayer".to_string()
    } else if ua.contains("hills") {
        "Hills".to_string()
    } else if ua.contains("emby") {
        "Emby".to_string()
    } else if ua.contains("vlc") {
        "VLC".to_string()
    } else if ua.trim().is_empty() {
        "未知".to_string()
    } else {
        "其他".to_string()
    }
}

/// 在资源库（`media_resources`）中为 STRM 记录匹配对应的分享资源：
/// 按网盘类型相同 + 标题/远端文件名近似匹配（完全相同优先，其次互相包含）。
pub async fn match_media_id(
    pool: &PgPool,
    provider: &str,
    title: &str,
    remote_name: &str,
) -> Option<i64> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM media_resources \
         WHERE provider = $1 AND ( \
             lower(title) = lower($2) \
             OR lower($2) LIKE '%' || lower(title) || '%' \
             OR lower($3) LIKE '%' || lower(title) || '%' \
             OR lower(title) LIKE '%' || lower($2) || '%' \
         ) \
         ORDER BY (lower(title) = lower($2)) DESC, id DESC LIMIT 1",
    )
    .bind(provider)
    .bind(title)
    .bind(remote_name)
    .fetch_optional(pool)
    .await
    .ok()?;
    row.map(|(id,)| id)
}

pub async fn find_user_by_play_key(
    pool: &PgPool,
    play_key: &str,
) -> Result<Option<(i64, String, String)>, ApiError> {
    let key = play_key.trim();
    if key.is_empty() || key.len() > 128 {
        return Ok(None);
    }
    let row: Option<(i64, String, String)> =
        sqlx::query_as("SELECT id, username, status FROM users WHERE play_key = $1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(row)
}

/// 重置用户播放密钥（旧的 STRM 播放地址立即失效）；不影响磁盘 STRM 文件。
pub async fn rotate_play_key(pool: &PgPool, user_id: i64) -> Result<String, ApiError> {
    let (key,): (String,) = sqlx::query_as(
        "UPDATE users SET play_key = md5(random()::text || clock_timestamp()::text || id::text), \
         updated_at = now() WHERE id = $1 RETURNING play_key",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(key)
}

/// 写入一条播放记录（失败只告警，不影响播放跳转本身）。
#[allow(clippy::too_many_arguments)]
pub async fn record_play(
    pool: &PgPool,
    user_id: i64,
    username: &str,
    media_id: Option<i64>,
    strm_file_id: Option<i64>,
    title: &str,
    provider: &str,
    client: &str,
    status: &str,
    detail: &str,
    ip: &str,
    user_agent: &str,
) {
    let title_short: String = title.chars().take(300).collect();
    let detail_short: String = detail.chars().take(500).collect();
    let ua_short: String = user_agent.chars().take(300).collect();
    if let Err(e) = sqlx::query(
        "INSERT INTO play_records (user_id, username, media_id, strm_file_id, title, provider, client, status, detail, ip, user_agent) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(user_id)
    .bind(username)
    .bind(media_id)
    .bind(strm_file_id)
    .bind(title_short)
    .bind(provider)
    .bind(client)
    .bind(status)
    .bind(detail_short)
    .bind(ip)
    .bind(ua_short)
    .execute(pool)
    .await
    {
        tracing::warn!("写入播放记录失败：{e}");
    }
}

/// 查询播放记录：`only_user = Some(id)` 只看该用户；None 查看全部（管理员）。
pub async fn list_records(
    pool: &PgPool,
    only_user: Option<i64>,
    limit: i64,
) -> Result<(Vec<PlayRecordDto>, i64), ApiError> {
    let limit = limit.clamp(1, RECORD_MAX_LIMIT);
    let cols = "id, user_id, username, media_id, strm_file_id, title, provider, client, status, detail, ip, user_agent, played_at";
    match only_user {
        Some(uid) => {
            let sql = format!(
                "SELECT {cols} FROM play_records WHERE user_id = $1 ORDER BY played_at DESC, id DESC LIMIT $2"
            );
            let items: Vec<PlayRecordDto> = sqlx::query_as(&sql)
                .bind(uid)
                .bind(limit)
                .fetch_all(pool)
                .await?;
            let (total,): (i64,) =
                sqlx::query_as("SELECT count(*) FROM play_records WHERE user_id = $1")
                    .bind(uid)
                    .fetch_one(pool)
                    .await?;
            Ok((items, total))
        }
        None => {
            let sql = format!(
                "SELECT {cols} FROM play_records ORDER BY played_at DESC, id DESC LIMIT $1"
            );
            let items: Vec<PlayRecordDto> = sqlx::query_as(&sql).bind(limit).fetch_all(pool).await?;
            let (total,): (i64,) = sqlx::query_as("SELECT count(*) FROM play_records")
                .fetch_one(pool)
                .await?;
            Ok((items, total))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_classification() {
        assert_eq!(classify_client("Infuse/7.8 (iOS)"), "Infuse");
        assert_eq!(classify_client("SenPlayer/2.0"), "SenPlayer");
        assert_eq!(classify_client("HillsPlayer/1.2"), "Hills");
        assert_eq!(classify_client("Emby/4.8 (Android)"), "Emby");
        assert_eq!(classify_client("VLC/3.0.20"), "VLC");
        assert_eq!(classify_client(""), "未知");
        assert_eq!(classify_client("curl/8.5"), "其他");
    }
}
