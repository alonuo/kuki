use axum::{
    extract::{Path, Query, State},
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
    let receipt: Option<(String, String, String)> = sqlx::query_as(
        "SELECT status, remote_file_id, remote_pickcode FROM user_media_receipts WHERE user_id = $1 AND media_id = $2",
    )
    .bind(claims.user_id)
    .bind(claims.media_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((status, remote_file_id, remote_pickcode)) = receipt else {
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
    if status == "cleaned" || remote_file_id.is_empty() {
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
            "网盘副本已清理或不存在",
            &ip,
            &user_agent,
        )
        .await;
        return Err(ApiError::not_found(
            "该资源的网盘副本已清理或不存在，请在面板重新转存后再试",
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

fn redirect_response(url: &str) -> Result<Response, ApiError> {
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

// ============================ 用户 STRM 播放地址（通过用户网盘 302 播放） ============================

async fn list_strm_items(
    state: &AppState,
    play_key: &str,
) -> Result<Vec<playback::StrmPlayItem>, ApiError> {
    let base = format!(
        "{}/api/play/u/{}/strm/",
        state.config.app_base_url.trim_end_matches('/'),
        play_key
    );
    let rows: Vec<(
        i64,
        i64,
        String,
        String,
        String,
        String,
        String,
        Option<i64>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT f.id, f.job_id, j.name, m.provider, f.title, f.remote_name, f.local_rel_path, f.media_id, mr.title \
         FROM strm_files f \
         JOIN strm_jobs j ON j.id = f.job_id \
         JOIN cloud_mounts m ON m.id = j.mount_id \
         LEFT JOIN media_resources mr ON mr.id = f.media_id \
         ORDER BY f.job_id, f.local_rel_path LIMIT 500",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                job_id,
                job_name,
                provider,
                title,
                remote_name,
                local_rel_path,
                media_id,
                media_title,
            )| playback::StrmPlayItem {
                strm_file_id: id,
                job_id,
                job_name,
                provider,
                title,
                remote_name,
                local_rel_path,
                media_id,
                media_title,
                playback_url: format!("{base}{id}"),
                matched: media_id.is_some(),
            },
        )
        .collect())
}

/// 当前用户的 STRM 播放地址列表（`/api/play/u/{play_key}/strm/{strm_file_id}`）。
pub async fn list_strm_play(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;
    let play_key: Option<(String,)> = sqlx::query_as("SELECT play_key FROM users WHERE id = $1")
        .bind(actor.id)
        .fetch_optional(&state.pool)
        .await?;
    let Some((play_key,)) = play_key else {
        return Err(ApiError::not_found("用户不存在"));
    };
    let items = list_strm_items(&state, &play_key).await?;
    let base = format!(
        "{}/api/play/u/{}/strm/",
        state.config.app_base_url.trim_end_matches('/'),
        play_key
    );
    Ok(Json(json!({
        "ok": true,
        "play_key": play_key,
        "base_url": base,
        "items": items,
    })))
}

/// 重置当前用户的播放密钥（旧 STRM 播放地址立即失效；不影响任何 .strm 文件）。
pub async fn rotate_play_key(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    let key = playback::rotate_play_key(&state.pool, actor.id).await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "play.key_rotate",
        "user",
        &actor.id.to_string(),
        "重置个人 STRM 播放密钥（旧播放地址立即失效；不改动任何 .strm 文件）",
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true, "play_key": key })))
}

#[derive(Deserialize, Default)]
pub struct RecordsQuery {
    #[serde(default)]
    limit: Option<i64>,
}

/// 播放记录：普通用户仅看自己的；拥有 player:manage 的管理员可看全部（scope=all）。
pub async fn list_play_records(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<RecordsQuery>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    let is_admin = actor.has("player:manage");
    let only = if is_admin { None } else { Some(actor.id) };
    let limit = query.limit.unwrap_or(playback::RECORD_DEFAULT_LIMIT);
    let (items, total) = playback::list_records(&state.pool, only, limit).await?;
    Ok(Json(json!({
        "ok": true,
        "scope": if is_admin { "all" } else { "own" },
        "total": total,
        "items": items,
    })))
}

/// 公开的 STRM 播放跳转（免登录，凭用户播放密钥）：
/// 1. 校验用户播放密钥（用户存在且未禁用）
/// 2. 读取 strm_files 记录（只读数据库，绝不修改磁盘上的 .strm 文件）
/// 3. 解析该 STRM 对应的资源分享链接（已关联的 media_id，或按标题/文件名自动匹配并回写数据库关联）
/// 4. 使用该用户自己的网盘 CK：复用已有未清理副本，否则自动转存分享链接
/// 5. 用用户 CK 换取最新直链 → 302 跳转；成功/失败都写入 play_records
pub async fn public_strm_play(
    State(state): State<AppState>,
    Path((play_key, strm_file_id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let ip = audit::client_ip(&headers);
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let client = playback::classify_client(&user_agent);

    let Some((user_id, username, status)) =
        playback::find_user_by_play_key(&state.pool, &play_key).await?
    else {
        return Err(ApiError::forbidden(
            "播放密钥无效（用户不存在或密钥已重置）",
        ));
    };
    if status != "active" {
        return Err(ApiError::forbidden("该用户已被禁用，无法播放"));
    }

    let strm: Option<(String, String, Option<i64>, String)> = sqlx::query_as(
        "SELECT f.title, f.remote_name, f.media_id, m.provider \
         FROM strm_files f \
         JOIN strm_jobs j ON j.id = f.job_id \
         JOIN cloud_mounts m ON m.id = j.mount_id \
         WHERE f.id = $1",
    )
    .bind(strm_file_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((strm_title, remote_name, linked_media, mount_provider)) = strm else {
        playback::record_play(
            &state.pool,
            user_id,
            &username,
            None,
            None,
            "",
            "",
            &client,
            "failed",
            "STRM 记录不存在（可能已被重新同步）",
            &ip,
            &user_agent,
        )
        .await;
        return Err(ApiError::not_found("STRM 记录不存在（可能已被重新同步）"));
    };

    // 解析 STRM 对应的资源分享链接
    let mut media: Option<(i64, String, String, String, String)> = None;
    if let Some(mid) = linked_media {
        media = sqlx::query_as(
            "SELECT id, title, provider, share_url, access_code FROM media_resources WHERE id = $1",
        )
        .bind(mid)
        .fetch_optional(&state.pool)
        .await?;
    }
    if media.is_none() {
        if let Some(mid) =
            playback::match_media_id(&state.pool, &mount_provider, &strm_title, &remote_name).await
        {
            media = sqlx::query_as(
                "SELECT id, title, provider, share_url, access_code FROM media_resources WHERE id = $1",
            )
            .bind(mid)
            .fetch_optional(&state.pool)
            .await?;
            if media.is_some() {
                // 仅回写数据库关联（不触碰任何 .strm 文件）
                let _ = sqlx::query("UPDATE strm_files SET media_id = $1 WHERE id = $2")
                    .bind(mid)
                    .bind(strm_file_id)
                    .execute(&state.pool)
                    .await;
            }
        }
    }
    let Some((media_id, media_title, provider, share_url, access_code)) = media else {
        playback::record_play(
            &state.pool,
            user_id,
            &username,
            None,
            Some(strm_file_id),
            &strm_title,
            &mount_provider,
            &client,
            "failed",
            "未找到该 STRM 对应的资源分享链接（请先在「资源管理」发布对应资源）",
            &ip,
            &user_agent,
        )
        .await;
        return Err(ApiError::not_found(
            "未找到该 STRM 对应的资源分享链接，请先在「资源管理」发布同名/同网盘资源",
        ));
    };

    let cookie_row: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(user_id)
    .bind(&provider)
    .fetch_optional(&state.pool)
    .await?;
    let Some((ciphertext,)) = cookie_row else {
        playback::record_play(
            &state.pool,
            user_id,
            &username,
            Some(media_id),
            Some(strm_file_id),
            &media_title,
            &provider,
            &client,
            "failed",
            &format!("用户未绑定 {provider} 网盘 CK"),
            &ip,
            &user_agent,
        )
        .await;
        return Err(ApiError::bad_request(format!(
            "请先在「网盘账号」绑定 {provider} 网盘 CK，才能通过自己的网盘 302 播放"
        )));
    };
    let plain_cookie = cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;

    // 复用未清理的网盘副本；没有则用该用户自己的 CK 自动转存资源分享链接
    let receipt: Option<(String, String, String)> = sqlx::query_as(
        "SELECT status, remote_file_id, remote_pickcode FROM user_media_receipts WHERE user_id = $1 AND media_id = $2",
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_optional(&state.pool)
    .await?;
    let (remote_file_id, remote_pickcode, transfer_note) = match receipt {
        Some((st, fid, pc)) if st != "cleaned" && !fid.is_empty() => {
            (fid, pc, "复用已有网盘副本")
        }
        _ => {
            let result = match cloud_transfer::transfer_share(
                state.config.cloud_driver_mock,
                &provider,
                &plain_cookie,
                &share_url,
                &access_code,
            )
            .await
            {
                Ok(r) => r,
                Err(e) => {
                    playback::record_play(
                        &state.pool,
                        user_id,
                        &username,
                        Some(media_id),
                        Some(strm_file_id),
                        &media_title,
                        &provider,
                        &client,
                        "failed",
                        &format!("自动转存失败：{}", e.user_message()),
                        &ip,
                        &user_agent,
                    )
                    .await;
                    return Err(e);
                }
            };
            sqlx::query(
                "INSERT INTO user_media_receipts (user_id, media_id, status, remote_file_id, remote_name, remote_pickcode, transferred_at) \
                 VALUES ($1, $2, 'received', $3, $4, $5, now()) \
                 ON CONFLICT (user_id, media_id) DO UPDATE SET \
                     status = 'received', received_at = now(), watched_at = NULL, cleaned_at = NULL, \
                     remote_file_id = EXCLUDED.remote_file_id, remote_name = EXCLUDED.remote_name, \
                     remote_pickcode = EXCLUDED.remote_pickcode, transferred_at = now(), updated_at = now()",
            )
            .bind(user_id)
            .bind(media_id)
            .bind(&result.remote_file_id)
            .bind(&result.remote_name)
            .bind(&result.remote_pickcode)
            .execute(&state.pool)
            .await?;
            (
                result.remote_file_id,
                result.remote_pickcode,
                "已用用户网盘自动转存分享链接",
            )
        }
    };

    let info = match cloud_transfer::play_url(
        state.config.cloud_driver_mock,
        &provider,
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
                user_id,
                &username,
                Some(media_id),
                Some(strm_file_id),
                &media_title,
                &provider,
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
        user_id,
        &username,
        Some(media_id),
        Some(strm_file_id),
        &media_title,
        &provider,
        &client,
        "played",
        &format!("{transfer_note}，302 跳转到用户网盘直链"),
        &ip,
        &user_agent,
    )
    .await;
    redirect_response(&info.url)
}
