use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    audit, auth,
    cloud,
    error::ApiError,
    models::CloudAccountDto,
    AppState,
};

#[derive(Deserialize)]
pub struct BindCookieReq {
    cookie: String,
}

pub async fn list_cloud_accounts(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<CloudAccountDto>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    let rows: Vec<(String, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT provider, cookie_masked, updated_at FROM cloud_accounts \
         WHERE user_id = $1 ORDER BY provider",
    )
    .bind(actor.id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(provider, masked_cookie, updated_at)| CloudAccountDto {
                provider,
                masked_cookie,
                updated_at,
            })
            .collect(),
    ))
}

/// 绑定（或覆盖）当前用户某个网盘的 CK。仅保存密文与脱敏预览，响应绝不返回完整 CK。
pub async fn bind_cloud_cookie(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(provider): Path<String>,
    Json(body): Json<BindCookieReq>,
) -> Result<Json<CloudAccountDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    let provider = cloud::validate_provider(&provider)?;
    let cookie = cloud::normalize_cookie(&body.cookie)?;
    cloud::validate_cookie(provider, &cookie)?;

    let ciphertext = cloud::encrypt_cookie(&state.config.ck_secret, &cookie)?;
    let masked = cloud::mask_cookie(&cookie);

    let (updated_at,): (DateTime<Utc>,) = sqlx::query_as(
        "INSERT INTO cloud_accounts (user_id, provider, cookie_ciphertext, cookie_masked) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id, provider) DO UPDATE SET \
             cookie_ciphertext = EXCLUDED.cookie_ciphertext, \
             cookie_masked = EXCLUDED.cookie_masked, \
             updated_at = now() \
         RETURNING updated_at",
    )
    .bind(actor.id)
    .bind(provider)
    .bind(&ciphertext)
    .bind(&masked)
    .fetch_one(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "cloud.bind_cookie",
        "cloud_account",
        provider,
        &format!("绑定了 {provider} 网盘 CK（{masked}）"),
        &audit::client_ip(&headers),
    )
    .await;

    Ok(Json(CloudAccountDto {
        provider: provider.to_string(),
        masked_cookie: masked,
        updated_at,
    }))
}

pub async fn unbind_cloud_cookie(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(provider): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    let provider = cloud::validate_provider(&provider)?;

    let result = sqlx::query("DELETE FROM cloud_accounts WHERE user_id = $1 AND provider = $2")
        .bind(actor.id)
        .bind(provider)
        .execute(&state.pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::not_found("尚未绑定该网盘的 CK"));
    }

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "cloud.unbind_cookie",
        "cloud_account",
        provider,
        &format!("解绑了 {provider} 网盘 CK"),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}
