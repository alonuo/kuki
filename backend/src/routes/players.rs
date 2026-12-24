use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    audit, auth, cloud, cloud_transfer,
    error::ApiError,
    playback, player,
    routes::media::load_media_row,
    AppState,
};

async fn require_player_admin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<auth::AuthUser, ApiError> {
    let actor = auth::require_user(state, headers).await?;
    actor.require("player:manage")?;
    Ok(actor)
}

// ============================ 播放器列表 / 配置 ============================

/// 登录用户可见已启用的播放器（不含密钥与 Emby 地址以外的服务器配置）；管理员（player:manage）可见全部配置。
pub async fn list_players(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Value>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require_any(&["media:read", "player:manage"])?;
    let is_admin = actor.has("player:manage");
    let rows = player::list_players(&state.pool).await?;
    let items: Vec<Value> = rows
        .iter()
        .filter(|r| is_admin || r.enabled)
        .map(|r| {
            let dto = player::to_dto(r);
            if is_admin {
                json!(dto)
            } else {
                json!({
                    "provider": dto.provider,
                    "name": dto.name,
                    "description": dto.description,
                    "enabled": dto.enabled,
                    "base_url": if dto.is_emby { dto.base_url } else { String::new() },
                    "has_api_key": false,
                    "deep_link_template": dto.deep_link_template,
                    "sort": dto.sort,
                    "updated_at": dto.updated_at,
                    "is_emby": dto.is_emby,
                })
            }
        })
        .collect();
    Ok(Json(items))
}

#[derive(Deserialize)]
pub struct UpdatePlayerReq {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "default_player_enabled")]
    enabled: bool,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    deep_link_template: String,
    #[serde(default = "default_player_sort")]
    sort: i32,
    /// None = 保持原 API Key；Some("") = 清除；Some(v) = 设置（加密存储，不回显）
    #[serde(default)]
    api_key: Option<String>,
}

fn default_player_enabled() -> bool {
    true
}

fn default_player_sort() -> i32 {
    100
}

pub async fn update_player(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(provider): Path<String>,
    Json(body): Json<UpdatePlayerReq>,
) -> Result<Json<player::PlayerDto>, ApiError> {
    let actor = require_player_admin(&state, &headers).await?;
    let row = player::update_player(
        &state.pool,
        &state.config.ck_secret,
        &provider,
        player::PlayerUpdate {
            name: body.name,
            description: body.description,
            enabled: body.enabled,
            base_url: body.base_url,
            deep_link_template: body.deep_link_template,
            sort: body.sort,
            api_key: body.api_key,
        },
        actor.id,
    )
    .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "player.update",
        "player",
        &row.provider,
        &format!(
            "更新播放器对接配置「{}」：启用={}，服务器地址={}，API Key={}，模板={}",
            row.name,
            row.enabled,
            if row.base_url.is_empty() {
                "—"
            } else {
                &row.base_url
            },
            if row.api_key_enc.as_deref().map(|s| !s.is_empty()).unwrap_or(false) {
                "已设置"
            } else {
                "未设置"
            },
            if row.deep_link_template.is_empty() {
                "—"
            } else {
                &row.deep_link_template
            }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(player::to_dto(&row)))
}

// ============================ Emby 服务器对接 ============================

#[derive(Deserialize, Default)]
pub struct EmbyOverrideReq {
    /// 可选：直接用本次请求里的地址/Key 测试，不保存
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
}

async fn emby_credentials(
    state: &AppState,
    body: &EmbyOverrideReq,
) -> Result<(String, String), ApiError> {
    let row = player::get_player(&state.pool, "emby").await?;
    let base_url = match body
        .base_url
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        Some(v) => player::validate_base_url(v)?,
        None => row.base_url.clone(),
    };
    if base_url.is_empty() && !state.config.emby_mock {
        return Err(ApiError::bad_request(
            "请先在「播放器对接」中配置 Emby 服务器地址并保存",
        ));
    }
    let api_key = match body
        .api_key
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        Some(v) => v.to_string(),
        None => {
            if state.config.emby_mock {
                row.api_key_enc
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .and_then(|enc| cloud::decrypt_cookie(&state.config.ck_secret, enc).ok())
                    .unwrap_or_else(|| "mock-emby-key".to_string())
            } else {
                player::emby_api_key(&state.config.ck_secret, &row)?
            }
        }
    };
    Ok((base_url, api_key))
}

pub async fn emby_test(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<EmbyOverrideReq>,
) -> Result<Json<Value>, ApiError> {
    let actor = require_player_admin(&state, &headers).await?;
    let (base_url, api_key) = emby_credentials(&state, &body).await?;
    let info = player::emby_test(state.config.emby_mock, &base_url, &api_key).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "player.emby_test",
        "player",
        "emby",
        &format!(
            "测试 Emby 连接：{}（版本 {}，mock={}）",
            info.server_name, info.version, info.mock
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "ok": true,
        "server_name": info.server_name,
        "version": info.version,
        "mock": info.mock,
    })))
}

pub async fn emby_libraries(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let actor = require_player_admin(&state, &headers).await?;
    let default_req = EmbyOverrideReq::default();
    let (base_url, api_key) = emby_credentials(&state, &default_req).await?;
    let items = player::emby_libraries(state.config.emby_mock, &base_url, &api_key).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "player.emby_libraries",
        "player",
        "emby",
        &format!("查看 Emby 媒体库：{} 个", items.len()),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true, "items": items })))
}

pub async fn emby_refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(_body): Json<EmbyOverrideReq>,
) -> Result<Json<Value>, ApiError> {
    let actor = require_player_admin(&state, &headers).await?;
    let default_req = EmbyOverrideReq::default();
    let (base_url, api_key) = emby_credentials(&state, &default_req).await?;
    let message = player::emby_refresh(state.config.emby_mock, &base_url, &api_key).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "player.emby_refresh",
        "player",
        "emby",
        &format!("触发 Emby 媒体库扫描：{message}"),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true, "message": message })))
}

pub async fn emby_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _actor = require_player_admin(&state, &headers).await?;
    let default_req = EmbyOverrideReq::default();
    let (base_url, api_key) = emby_credentials(&state, &default_req).await?;
    let items = player::emby_sessions(state.config.emby_mock, &base_url, &api_key).await?;
    Ok(Json(json!({ "ok": true, "items": items })))
}

// ============================ 签名播放链接（供外部播放器使用） ============================

#[derive(Deserialize)]
pub struct PlayLinkReq {
    media_id: i64,
    #[serde(default)]
    ttl_secs: Option<i64>,
}

/// 为当前用户已转存的资源生成签名播放链接（不直接暴露网盘直链；外部播放器访问该链接时会换取最新直链）。
pub async fn create_play_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PlayLinkReq>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;

    let row = load_media_row(&state.pool, body.media_id).await?;
    let receipt: Option<(String, String)> = sqlx::query_as(
        "SELECT status, remote_file_id FROM user_media_receipts WHERE user_id = $1 AND media_id = $2",
    )
    .bind(actor.id)
    .bind(body.media_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((status, remote_file_id)) = receipt else {
        return Err(ApiError::bad_request(
            "请先将资源“转存到网盘”，再生成播放器播放链接",
        ));
    };
    if status == "cleaned" {
        return Err(ApiError::bad_request(
            "该资源已清理，请先重新转存到网盘再生成播放链接",
        ));
    }
    if remote_file_id.is_empty() {
        return Err(ApiError::bad_request(
            "尚未转存到网盘（仅“接收”不会生成网盘副本），请先点击“转存到网盘”",
        ));
    }

    let ttl = player::play_link_ttl(body.ttl_secs);
    let exp = Utc::now().timestamp() + ttl;
    let token = player::sign_play_token(&state.config.ck_secret, body.media_id, actor.id, exp);
    let url = player::absolute_play_url(&state.config.app_base_url, &token);
    let expires_at = chrono::DateTime::<Utc>::from_timestamp(exp, 0)
        .map(|d| d.to_rfc3339())
        .unwrap_or_default();

    let players = player::list_players(&state.pool).await?;
    let links: Vec<Value> = players
        .iter()
        .filter(|p| p.enabled)
        .map(|p| {
            json!({
                "provider": p.provider,
                "name": p.name,
                "deep_link": player::render_deep_link(&p.deep_link_template, &url, &row.title),
                "base_url": if p.provider == "emby" { p.base_url.clone() } else { String::new() },
            })
        })
        .collect();

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "play.link",
        "media",
        &body.media_id.to_string(),
        &format!(
            "生成播放器签名链接《{}》（有效期 {} 秒）",
            row.title, ttl
        ),
        &audit::client_ip(&headers),
    )
    .await;

    Ok(Json(json!({
        "ok": true,
        "media_id": body.media_id,
        "title": row.title,
        "url": url,
        "token": token,
        "expires_in": ttl,
        "expires_at": expires_at,
        "players": links,
    })))
}

/// 公开签名播放跳转：外部播放器（Infuse / SenPlayer / Hills / Emby / 浏览器）直接 GET，无需 Cookie。
/// 校验签名与有效期 → 校验该用户仍持有未清理的网盘副本 → 换取最新直链 → 302 跳转（不缓存）。
/// 公开签名播放跳转：外部播放器（Infuse / SenPlayer / Hills / Emby / 浏览器）直接 GET，无需 Cookie。
/// 校验签名与有效期 → 校验用户状态与未清理的网盘副本 → 换取最新直链 → 302 跳转（不缓存）并记录播放。
pub async fn public_play(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let ip = audit::client_ip(&headers);
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let client = playback::classify_client(&user_agent);

    let claims = player::verify_play_token(&state.config.ck_secret, &token)?;
    let user_row: Option<(String, String)> =
        sqlx::query_as("SELECT username, status FROM users WHERE id = $1")
            .bind(claims.user_id)
            .fetch_optional(&state.pool)
            .await?;
    let Some((username, user_status)) = user_row else {
        return Err(ApiError::unauthorized("生成该链接的用户已不存在"));
    };
    if user_status != "active" {
        return Err(ApiError::forbidden("该用户已被禁用，无法播放"));
    }

    let row = load_media_row(&state.pool, claims.media_id).await?;
    let receipt: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT status, remote_file_id, remote_pickcode, provider FROM user_media_receipts WHERE user_id = $1 AND media_id = $2",
    )
    .bind(claims.user_id)
    .bind(claims.media_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((status, remote_file_id, remote_pickcode, receipt_provider)) = receipt else {
        playback::record_play(
            &state.pool,
            claims.user_id,
            &username,
            Some(claims.media_id),
            None,
            &row.title,
            &row.provider,
            &client,
            "failed",
            "未找到对应的转存记录",
            &ip,
            &user_agent,
        )
        .await;
        return Err(ApiError::not_found(
            "未找到对应的转存记录，请先在面板把资源转存到网盘",
        ));
    };
    if status == "cleaned" || remote_file_id.is_empty() || receipt_provider.trim() != row.provider
    {
        playback::record_play(
            &state.pool,
            claims.user_id,
            &username,
            Some(claims.media_id),
            None,
            &row.title,
            &row.provider,
            &client,
            "failed",
            "网盘副本已清理、不存在或网盘类型与资源不一致",
            &ip,
            &user_agent,
        )
        .await;
        return Err(ApiError::not_found(
            "该资源的网盘副本已清理、不存在或网盘类型不一致，请在面板重新转存后再试",
        ));
    }
    let cookie: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(claims.user_id)
    .bind(&row.provider)
    .fetch_optional(&state.pool)
    .await?;
    let Some((ciphertext,)) = cookie else {
        playback::record_play(
            &state.pool,
            claims.user_id,
            &username,
            Some(claims.media_id),
            None,
            &row.title,
            &row.provider,
            &client,
            "failed",
            "用户已解绑网盘 CK",
            &ip,
            &user_agent,
        )
        .await;
        return Err(ApiError::bad_request(format!(
            "生成该链接的用户已解绑 {} 网盘 CK，无法换取播放直链",
            row.provider
        )));
    };
    let plain_cookie = cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;
    let info = match cloud_transfer::play_url(
        state.config.cloud_driver_mock,
        &row.provider,
        &plain_cookie,
        &remote_file_id,
        &remote_pickcode,
    )
    .await
    {
        Ok(i) => i,
        Err(e) => {
            playback::record_play(
                &state.pool,
                claims.user_id,
                &username,
                Some(claims.media_id),
                None,
                &row.title,
                &row.provider,
                &client,
                "failed",
                &format!("获取直链失败：{}", e.user_message()),
                &ip,
                &user_agent,
            )
            .await;
            return Err(e);
        }
    };
    playback::record_play(
        &state.pool,
        claims.user_id,
        &username,
        Some(claims.media_id),
        None,
        &row.title,
        &row.provider,
        &client,
        "played",
        "302 跳转到用户网盘直链",
        &ip,
        &user_agent,
    )
    .await;
    redirect_response(&info.url)
}

pub(super) fn redirect_response(url: &str) -> Result<Response, ApiError> {
    let mut resp = StatusCode::FOUND.into_response();
    match HeaderValue::from_str(url) {
        Ok(v) => {
            resp.headers_mut().insert(header::LOCATION, v);
        }
        Err(_) => {
            return Err(ApiError::BadGateway(
                "播放直链包含非法字符，无法跳转".to_string(),
            ));
        }
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

