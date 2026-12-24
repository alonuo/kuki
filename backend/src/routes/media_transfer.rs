use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use serde_json::{json, Value};

use crate::{
    audit, auth, cloud, cloud_transfer,
    error::ApiError,
    routes::media::load_media_row,
    AppState,
};

/// 转存：用当前用户自己的 CK 把资源分享链接转存到本人网盘，并记录接收状态。
pub async fn transfer_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;

    let row = load_media_row(&state.pool, id).await?;
    let cookie: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(actor.id)
    .bind(&row.provider)
    .fetch_optional(&state.pool)
    .await?;
    let Some((ciphertext,)) = cookie else {
        return Err(ApiError::bad_request(format!(
            "请先在同账号的“网盘账号”页面绑定 {} 网盘 CK，再转存该资源",
            row.provider
        )));
    };
    let plain_cookie = cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;

    let result = cloud_transfer::transfer_share(
        state.config.cloud_driver_mock,
        &row.provider,
        &plain_cookie,
        &row.share_url,
        &row.access_code,
    )
    .await?;

    // 仅更新当前用户自己的接收记录（转存到本人网盘）；不影响管理员资源或其他用户
    sqlx::query(
        "INSERT INTO user_media_receipts (user_id, media_id, status, provider, remote_file_id, remote_name, remote_pickcode, transferred_at) \
         VALUES ($1, $2, 'received', $3, $4, $5, $6, now()) \
         ON CONFLICT (user_id, media_id) DO UPDATE SET \
             status = 'received', received_at = now(), watched_at = NULL, cleaned_at = NULL, \
             provider = EXCLUDED.provider, \
             remote_file_id = EXCLUDED.remote_file_id, remote_name = EXCLUDED.remote_name, \
             remote_pickcode = EXCLUDED.remote_pickcode, transferred_at = now(), updated_at = now()",
    )
    .bind(actor.id)
    .bind(id)
    .bind(&row.provider)
    .bind(&result.remote_file_id)
    .bind(&result.remote_name)
    .bind(&result.remote_pickcode)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.transfer",
        "media",
        &id.to_string(),
        &format!(
            "转存资源《{}》到本人 {} 网盘（{}）",
            row.title, row.provider, result.remote_name
        ),
        &audit::client_ip(&headers),
    )
    .await;

    Ok(Json(json!({
        "ok": true,
        "id": row.id,
        "title": row.title,
        "provider": row.provider,
        "share_url": row.share_url,
        "access_code": row.access_code,
        "remote_file_id": result.remote_file_id,
        "remote_name": result.remote_name,
        "remote_pickcode": result.remote_pickcode
    })))
}

/// 直链播放：用当前用户自己的 CK 为已转存到本人网盘的副本换取临时播放/下载直链。
pub async fn play_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;

    let row = load_media_row(&state.pool, id).await?;
    let receipt: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT status, remote_file_id, remote_pickcode, provider FROM user_media_receipts WHERE user_id = $1 AND media_id = $2",
    )
    .bind(actor.id)
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((status, remote_file_id, remote_pickcode, receipt_provider)) = receipt else {
        return Err(ApiError::bad_request(
            "请先将资源“转存到网盘”，再获取播放直链",
        ));
    };
    if status == "cleaned" {
        return Err(ApiError::bad_request(
            "该资源已清理，请先重新转存到网盘再播放",
        ));
    }
    if receipt_provider.trim() != row.provider {
        return Err(ApiError::bad_request(
            "该资源的转存记录网盘类型与当前资源不一致，请先重新转存到网盘再播放",
        ));
    }
    if remote_file_id.is_empty() {
        return Err(ApiError::bad_request(
            "尚未转存到网盘（仅“接收”不会生成网盘副本），请先点击“转存到网盘”",
        ));
    }

    let cookie: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(actor.id)
    .bind(&row.provider)
    .fetch_optional(&state.pool)
    .await?;
    let Some((ciphertext,)) = cookie else {
        return Err(ApiError::bad_request(format!(
            "请先在同账号的“网盘账号”页面绑定 {} 网盘 CK，再获取播放直链",
            row.provider
        )));
    };
    let plain_cookie = cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;

    let info = cloud_transfer::play_url(
        state.config.cloud_driver_mock,
        &row.provider,
        &plain_cookie,
        &remote_file_id,
        &remote_pickcode,
    )
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.play",
        "media",
        &id.to_string(),
        &format!("获取播放直链《{}》（{}）", row.title, row.provider),
        &audit::client_ip(&headers),
    )
    .await;

    Ok(Json(json!({
        "url": info.url,
        "provider": row.provider,
        "expires_hint": info.expires_hint,
        "mock": info.mock
    })))
}
