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
    /// 是否已缓存自动生成的分享链接（分享源就绪）
    pub share_ready: bool,
    /// 分享状态：none / pending / ready / failed
    pub share_state: String,
    /// 分享创建失败原因（空串表示无错误）
    pub share_error: String,
    /// 分享方式：share=自动分享（默认）/ direct=管理员源盘直出（极端降级）
    pub share_mode: String,
    /// 当前用户在该 STRM 上的网盘副本状态（received / watched / cleaned；未转存为 null）
    pub receipt_status: Option<String>,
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

/// 一条可用于 STRM 播放的本地挂载 / STRM 记录（分享源信息）。
#[derive(Debug, Clone)]
pub struct StrmSource {
    pub title: String,
    pub remote_name: String,
    /// 管理员网盘里的源文件标识（只读使用，绝不删除）
    pub remote_file_id: String,
    pub remote_pickcode: String,
    /// 已缓存的自动分享链接（为空时由面板用挂载所属管理员的 CK 自动创建并写回数据库）
    pub share_url: String,
    pub access_code: String,
    pub provider: String,
    /// 挂载所属管理员（自动创建分享时使用其网盘 CK）
    pub mount_owner: Option<i64>,
    /// 分享状态：none / pending / ready / failed
    pub share_state: String,
    pub share_error: String,
    pub share_attempts: i32,
    pub share_next_retry_at: Option<DateTime<Utc>>,
    /// 分享方式：share=自动创建分享（默认），direct=管理员源盘直出（极端降级）
    pub share_mode: String,
}

pub async fn load_strm_source(
    pool: &PgPool,
    strm_file_id: i64,
) -> Result<Option<StrmSource>, ApiError> {
    let row: Option<(
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        Option<i64>,
        String,
        String,
        i32,
        Option<DateTime<Utc>>,
        String,
    )> = sqlx::query_as(
        "SELECT f.title, f.remote_name, f.remote_file_id, f.remote_pickcode, f.share_url, f.access_code, m.provider, m.created_by, \
                f.share_state, f.share_error, f.share_attempts, f.share_next_retry_at, f.share_mode \
         FROM strm_files f \
         JOIN strm_jobs j ON j.id = f.job_id \
         JOIN cloud_mounts m ON m.id = j.mount_id \
         WHERE f.id = $1",
    )
    .bind(strm_file_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(
        |(
            title,
            remote_name,
            remote_file_id,
            remote_pickcode,
            share_url,
            access_code,
            provider,
            mount_owner,
            share_state,
            share_error,
            share_attempts,
            share_next_retry_at,
            share_mode,
        )| StrmSource {
            title,
            remote_name,
            remote_file_id,
            remote_pickcode,
            share_url,
            access_code,
            provider,
            mount_owner,
            share_state,
            share_error,
            share_attempts,
            share_next_retry_at,
            share_mode,
        },
    ))
}

/// 用户在某条 STRM 上的网盘副本收据：返回 (status, remote_file_id, remote_pickcode)。
/// 这里的 `remote_file_id` 永远属于用户自己的网盘，清理时只会删除这份副本。
pub async fn find_strm_receipt(
    pool: &PgPool,
    user_id: i64,
    strm_file_id: i64,
) -> Result<Option<(String, String, String)>, ApiError> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT status, remote_file_id, remote_pickcode FROM strm_receipts WHERE user_id = $1 AND strm_file_id = $2",
    )
    .bind(user_id)
    .bind(strm_file_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// 记录 / 重置用户在某条 STRM 上的网盘副本（转存到用户自己网盘后调用）。
#[allow(clippy::too_many_arguments)]
pub async fn upsert_strm_receipt(
    pool: &PgPool,
    user_id: i64,
    strm_file_id: i64,
    provider: &str,
    remote_file_id: &str,
    remote_name: &str,
    remote_pickcode: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO strm_receipts (user_id, strm_file_id, provider, remote_file_id, remote_name, remote_pickcode, status, transferred_at) \
         VALUES ($1, $2, $3, $4, $5, $6, 'received', now()) \
         ON CONFLICT (user_id, strm_file_id) DO UPDATE SET \
             provider = EXCLUDED.provider, status = 'received', received_at = now(), watched_at = NULL, cleaned_at = NULL, \
             remote_file_id = EXCLUDED.remote_file_id, remote_name = EXCLUDED.remote_name, \
             remote_pickcode = EXCLUDED.remote_pickcode, transferred_at = now(), updated_at = now()",
    )
    .bind(user_id)
    .bind(strm_file_id)
    .bind(provider)
    .bind(remote_file_id)
    .bind(remote_name)
    .bind(remote_pickcode)
    .execute(pool)
    .await?;
    Ok(())
}

/// 更新用户自己的 STRM 副本状态（watched：已看完；cleaned：已清理用户网盘副本）。
pub async fn mark_strm_receipt_status(
    pool: &PgPool,
    user_id: i64,
    strm_file_id: i64,
    status: &str,
) -> Result<bool, ApiError> {
    let res = match status {
        "watched" => {
            sqlx::query(
                "UPDATE strm_receipts SET status = 'watched', watched_at = now(), updated_at = now() \
                 WHERE user_id = $1 AND strm_file_id = $2 AND status <> 'cleaned'",
            )
            .bind(user_id)
            .bind(strm_file_id)
            .execute(pool)
            .await?
        }
        "cleaned" => {
            sqlx::query(
                "UPDATE strm_receipts SET status = 'cleaned', cleaned_at = now(), updated_at = now() \
                 WHERE user_id = $1 AND strm_file_id = $2",
            )
            .bind(user_id)
            .bind(strm_file_id)
            .execute(pool)
            .await?
        }
        _ => return Ok(false),
    };
    Ok(res.rows_affected() > 0)
}

/// 分享创建失败后的冷却秒数（递进退避，避免频繁打网盘接口触发风控）。
pub fn share_backoff_secs(attempts: i32) -> i64 {
    match attempts {
        1 => 15,
        2 => 30,
        3 => 60,
        _ => 300,
    }
}

/// 标记分享已就绪并写入缓存（只写数据库，不改动磁盘上的 .strm 文件）。
pub async fn mark_share_ready(
    pool: &PgPool,
    strm_file_id: i64,
    share_url: &str,
    access_code: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE strm_files SET share_url = $1, access_code = $2, share_state = 'ready', share_error = '', \
         share_attempts = 0, share_next_retry_at = NULL, share_at = now(), share_checked_at = now() WHERE id = $3",
    )
    .bind(share_url)
    .bind(access_code)
    .bind(strm_file_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 标记分享创建失败：记录原因与重试冷却时间；连续失败达到阈值（3 次）或 `fallback_direct` 时降级为管理员源盘直出。
pub async fn mark_share_failed(
    pool: &PgPool,
    strm_file_id: i64,
    error: &str,
    attempts: i32,
    retry_after_secs: i64,
    fallback_direct: bool,
) -> Result<(), ApiError> {
    let error_short: String = error.chars().take(500).collect();
    sqlx::query(
        "UPDATE strm_files SET share_state = 'failed', share_error = $1, share_attempts = $2, share_checked_at = now(), \
         share_next_retry_at = CASE WHEN $3 > 0 THEN now() + make_interval(secs => $3::double precision) ELSE NULL END, \
         share_mode = CASE WHEN $4 THEN 'direct' ELSE share_mode END \
         WHERE id = $5",
    )
    .bind(error_short)
    .bind(attempts)
    .bind(retry_after_secs)
    .bind(fallback_direct)
    .bind(strm_file_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 标记分享已创建但尚未生效：保留缓存链接，冷却后沿用同一分享重试；
/// 多次（5 次）仍不可用则清空缓存并标为 failed，让后续重建分享。
pub async fn mark_share_pending(
    pool: &PgPool,
    strm_file_id: i64,
    error: &str,
    retry_after_secs: i64,
) -> Result<(), ApiError> {
    let error_short: String = error.chars().take(500).collect();
    sqlx::query(
        "UPDATE strm_files SET \
         share_state = CASE WHEN share_attempts + 1 >= 5 THEN 'failed' ELSE 'pending' END, \
         share_url = CASE WHEN share_attempts + 1 >= 5 THEN '' ELSE share_url END, \
         access_code = CASE WHEN share_attempts + 1 >= 5 THEN '' ELSE access_code END, \
         share_error = $1, share_attempts = share_attempts + 1, share_checked_at = now(), \
         share_next_retry_at = now() + make_interval(secs => $2::double precision) \
         WHERE id = $3",
    )
    .bind(error_short)
    .bind(retry_after_secs)
    .bind(strm_file_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 管理员切换某条 STRM 的分享方式：share（自动分享，默认）/ direct（管理员源盘直出，极端降级）。
pub async fn set_share_mode(
    pool: &PgPool,
    strm_file_id: i64,
    mode: &str,
) -> Result<bool, ApiError> {
    let res = if mode == "direct" {
        sqlx::query(
            "UPDATE strm_files SET share_mode = 'direct', share_checked_at = now() WHERE id = $1",
        )
        .bind(strm_file_id)
        .execute(pool)
        .await?
    } else {
        sqlx::query(
            "UPDATE strm_files SET share_mode = 'share', \
             share_state = CASE WHEN share_url <> '' THEN 'ready' ELSE 'none' END, \
             share_error = '', share_attempts = 0, share_next_retry_at = NULL, share_checked_at = now() WHERE id = $1",
        )
        .bind(strm_file_id)
        .execute(pool)
        .await?
    };
    Ok(res.rows_affected() > 0)
}

/// 预热某个同步任务的分享链接（刮削 / 同步完成后调用，也可由管理员手动触发）：
/// 只为「自动分享模式 + 尚无可用分享缓存 + 不在冷却期」的记录创建分享，已就绪的记录不会重复创建。
/// 返回 (成功数, 失败数)。
pub async fn prewarm_job_shares(
    pool: &PgPool,
    ck_secret: &str,
    mock: bool,
    job_id: i64,
    limit: i64,
) -> (i64, i64) {
    let rows: Vec<(i64, String, String, String, String, Option<i64>, i32)> = match sqlx::query_as(
        "SELECT f.id, f.remote_name, f.remote_file_id, f.remote_pickcode, m.provider, m.created_by, f.share_attempts \
         FROM strm_files f \
         JOIN strm_jobs j ON j.id = f.job_id \
         JOIN cloud_mounts m ON m.id = j.mount_id \
         WHERE f.job_id = $1 AND f.share_mode = 'share' \
           AND (f.share_url = '' OR f.share_state = 'failed') \
           AND (f.share_next_retry_at IS NULL OR f.share_next_retry_at <= now()) \
         ORDER BY f.id LIMIT $2",
    )
    .bind(job_id)
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("读取待预热 STRM 分享列表失败：{e}");
            return (0, 0);
        }
    };
    let mut ok = 0i64;
    let mut failed = 0i64;
    let mut owner_cookies: std::collections::HashMap<(i64, String), Option<String>> =
        std::collections::HashMap::new();
    for (id, remote_name, remote_file_id, remote_pickcode, provider, owner, attempts) in rows {
        let Some(owner_id) = owner else {
            let _ = mark_share_failed(
                pool,
                id,
                "STRM 挂载未记录所属管理员账号，无法自动创建分享",
                attempts + 1,
                0,
                true,
            )
            .await;
            failed += 1;
            continue;
        };
        let key = (owner_id, provider.clone());
        let cookie_plain = if let Some(cached) = owner_cookies.get(&key) {
            cached.clone()
        } else {
            let ct: Option<(String,)> = sqlx::query_as(
                "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
            )
            .bind(owner_id)
            .bind(&provider)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let plain = ct.and_then(|(c,)| crate::cloud::decrypt_cookie(ck_secret, &c).ok());
            owner_cookies.insert(key, plain.clone());
            plain
        };
        let Some(plain) = cookie_plain else {
            let msg = format!("挂载所属管理员未绑定 {provider} 网盘 CK");
            let next = attempts + 1;
            let _ = mark_share_failed(pool, id, &msg, next, share_backoff_secs(next), next >= 3).await;
            failed += 1;
            continue;
        };
        match crate::cloud_transfer::create_share(
            mock,
            &provider,
            &plain,
            &remote_file_id,
            &remote_pickcode,
            &remote_name,
        )
        .await
        {
            Ok(share) => {
                let _ = mark_share_ready(pool, id, &share.share_url, &share.access_code).await;
                ok += 1;
            }
            Err(e) => {
                let msg = e.user_message().to_string();
                let next = attempts + 1;
                let _ = mark_share_failed(pool, id, &msg, next, share_backoff_secs(next), next >= 3).await;
                failed += 1;
            }
        }
        if !mock {
            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        }
    }
    (ok, failed)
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
