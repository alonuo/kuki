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

/// 转存时若碰到「分享尚未生效」，每次重试间隔与最多尝试次数（合计等待约 6 秒）
const SHARE_WAIT_ATTEMPTS: u32 = 4;
const SHARE_WAIT_MS: u64 = 1500;

/// 返回 503 + Retry-After 的 JSON 响应（播放器会自动稍后重试，不把未生效的分享判死）。
fn retry_later_response(retry_after_secs: i64, message: &str) -> Response {
    let secs = retry_after_secs.clamp(1, 21600);
    let mut resp = (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": message, "retry_after": secs })),
    )
        .into_response();
    if let Ok(v) = HeaderValue::from_str(&secs.to_string()) {
        resp.headers_mut().insert(header::RETRY_AFTER, v);
    }
    resp
}

// ============================ 用户 STRM 播放地址（通过用户网盘 302 播放） ============================

async fn list_strm_items(
    state: &AppState,
    user_id: i64,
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
        String,
        Option<String>,
        String,
        String,
    )> = sqlx::query_as(
        "SELECT f.id, f.job_id, j.name, m.provider, f.title, f.remote_name, f.local_rel_path, f.media_id, mr.title, \
                f.share_url, r.status, f.share_state, f.share_error \
         FROM strm_files f \
         JOIN strm_jobs j ON j.id = f.job_id \
         JOIN cloud_mounts m ON m.id = j.mount_id \
         LEFT JOIN media_resources mr ON mr.id = f.media_id \
         LEFT JOIN strm_receipts r ON r.strm_file_id = f.id AND r.user_id = $1 \
         ORDER BY f.job_id, f.local_rel_path LIMIT 500",
    )
    .bind(user_id)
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
                share_url,
                receipt_status,
                share_state,
                share_error,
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
                share_ready: !share_url.trim().is_empty() && share_state == "ready",
                share_state,
                share_error,
                receipt_status,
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
    let items = list_strm_items(&state, actor.id, &play_key).await?;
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

/// 公开的 STRM 播放跳转（免登录，凭用户播放密钥）—— 直接按本地挂载 / STRM 记录分享：
/// 1. 校验用户播放密钥（用户存在且未禁用）
/// 2. 读取本地 STRM 记录（只读数据库，绝不修改磁盘上的 .strm 文件）
/// 3. 已有可用用户副本：直接用用户自己的 CK 换直链 302（不依赖分享状态，分享冷却不影响已有副本的用户）
/// 4. 没有副本：分享状态机 ready 复用缓存；冷却期返回 503 + Retry-After（不请求网盘）；
///    否则原子抢占创建权后用挂载所属管理员的 CK 创建分享（并发不会重复创建）；失败只长退避重试，
///    不降级、不走管理员账号流量，不改动管理员网盘里的文件与已有分享
/// 5. 原子抢占转存权后用用户自己的 CK 转存分享（分享未生效时最多等待约 6 秒重试），换取最新直链 302；
///    成功/失败都写入 play_records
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

    let Some(src) = playback::load_strm_source(&state.pool, strm_file_id).await? else {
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
    let title = if src.title.trim().is_empty() {
        src.remote_name.clone()
    } else {
        src.title.clone()
    };

    // 用户自己的网盘 CK（播放、转存、清理都只用用户自己的 CK，不触碰管理员网盘）
    let cookie_row: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(user_id)
    .bind(&src.provider)
    .fetch_optional(&state.pool)
    .await?;
    let plain_cookie: Option<String> = match cookie_row {
        Some((ct,)) => Some(cloud::decrypt_cookie(&state.config.ck_secret, &ct)?),
        None => None,
    };

    // 0) 已有可用副本且收据网盘类型与当前 STRM 一致：直接复用副本播放，不依赖分享状态
    let receipt = playback::find_strm_receipt(&state.pool, user_id, strm_file_id).await?;
    let receipt_provider =
        playback::find_strm_receipt_provider(&state.pool, user_id, strm_file_id).await?;
    let receipt_provider_matches = matches!(receipt_provider.as_deref(), Some(p) if p == src.provider);
    let existing_copy: Option<(String, String)> = match &receipt {
        Some((st, fid, pc)) if st != "cleaned" && !fid.is_empty() && receipt_provider_matches => {
            Some((fid.clone(), pc.clone()))
        }
        _ => None,
    };
    if let Some((fid, pc)) = existing_copy {
        let Some(plain_cookie) = plain_cookie.as_deref() else {
            playback::record_play(
                &state.pool,
                user_id,
                &username,
                None,
                Some(strm_file_id),
                &title,
                &src.provider,
                &client,
                "failed",
                &format!("用户未绑定 {} 网盘 CK", src.provider),
                &ip,
                &user_agent,
            )
            .await;
            return Err(ApiError::bad_request(format!(
                "请先在「网盘账号」绑定 {} 网盘 CK，才能通过自己的网盘 302 播放",
                src.provider
            )));
        };
        let info = match cloud_transfer::play_url(
            state.config.cloud_driver_mock,
            &src.provider,
            plain_cookie,
            &fid,
            &pc,
        )
        .await
        {
            Ok(i) => i,
            Err(e) => {
                playback::record_play(
                    &state.pool,
                    user_id,
                    &username,
                    None,
                    Some(strm_file_id),
                    &title,
                    &src.provider,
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
            None,
            Some(strm_file_id),
            &title,
            &src.provider,
            &client,
            "played",
            "复用已有网盘副本，302 跳转到用户网盘直链",
            &ip,
            &user_agent,
        )
        .await;
        return redirect_response(&info.url);
    }

    // 1) 没有可用副本 → 确保分享可用：ready 直接复用缓存；冷却期返回 503+Retry-After；
    //    否则先原子抢占（避免并发重复创建管理员分享），抢占成功才调用网盘分享接口
    let now = Utc::now();
    let retry_in = |t: Option<chrono::DateTime<chrono::Utc>>| -> i64 {
        t.map(|t| (t - now).num_seconds().max(0)).unwrap_or(0)
    };
    let share_cache_usable = !src.share_url.trim().is_empty() && src.share_state != "failed";
    let cached_share: Option<(String, String)> = if share_cache_usable {
        if src.share_state == "pending" {
            let wait = retry_in(src.share_next_retry_at);
            if wait > 0 {
                playback::record_play(
                    &state.pool,
                    user_id,
                    &username,
                    None,
                    Some(strm_file_id),
                    &title,
                    &src.provider,
                    &client,
                    "failed",
                    "分享链接仍在生效中，稍后自动重试",
                    &ip,
                    &user_agent,
                )
                .await;
                return Ok(retry_later_response(
                    wait,
                    "网盘分享链接仍在生效中，请稍后重试（播放器会自动重试）",
                ));
            }
        }
        Some((src.share_url.clone(), src.access_code.clone()))
    } else {
        let wait = if src.share_state == "pending" || src.share_state == "failed" {
            retry_in(src.share_next_retry_at)
        } else {
            0
        };
        if wait > 0 {
            playback::record_play(
                &state.pool,
                user_id,
                &username,
                None,
                Some(strm_file_id),
                &title,
                &src.provider,
                &client,
                "failed",
                "分享准备中或冷却中，稍后自动重试",
                &ip,
                &user_agent,
            )
            .await;
            return Ok(retry_later_response(
                wait,
                "网盘分享链接准备中，请稍后重试（播放器会自动重试）",
            ));
        }
        None
    };
    let (share_url, access_code) = if let Some(cache) = cached_share {
        cache
    } else {
        // 原子抢占创建权：并发播放/预热同时到达时只有一个请求会调用管理员分享接口
        let claimed = playback::claim_strm_share(&state.pool, strm_file_id, false).await?;
        if !claimed {
            // 没抢到：可能另一个请求正在创建或刚刚完成 → 重读一次快照
            let maybe_cache = playback::load_strm_source(&state.pool, strm_file_id)
                .await?
                .and_then(|s| {
                    if !s.share_url.trim().is_empty() && s.share_state != "failed" {
                        Some((s.share_url, s.access_code))
                    } else {
                        None
                    }
                });
            if let Some(cache) = maybe_cache {
                cache
            } else {
                playback::record_play(
                    &state.pool,
                    user_id,
                    &username,
                    None,
                    Some(strm_file_id),
                    &title,
                    &src.provider,
                    &client,
                    "failed",
                    "分享正在由其他请求创建中，稍后自动重试",
                    &ip,
                    &user_agent,
                )
                .await;
                return Ok(retry_later_response(
                    10,
                    "网盘分享链接生成中，请稍后重试（播放器会自动重试）",
                ));
            }
        } else {
            let attempts = src.share_attempts + 1;
            let Some(owner_id) = src.mount_owner else {
                let msg = "STRM 挂载未记录所属管理员账号，无法自动创建分享链接";
                if let Err(e) = playback::mark_share_failed(
                    &state.pool,
                    strm_file_id,
                    msg,
                    attempts,
                    playback::share_backoff_secs(attempts),
                )
                .await
                {
                    tracing::warn!("写入 STRM 分享失败状态出错 #{strm_file_id}：{e}");
                }
                playback::record_play(
                    &state.pool,
                    user_id,
                    &username,
                    None,
                    Some(strm_file_id),
                    &title,
                    &src.provider,
                    &client,
                    "failed",
                    msg,
                    &ip,
                    &user_agent,
                )
                .await;
                return Err(ApiError::bad_request(msg));
            };
            let owner_cookie: Option<(String,)> = sqlx::query_as(
                "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
            )
            .bind(owner_id)
            .bind(&src.provider)
            .fetch_optional(&state.pool)
            .await?;
            let Some((owner_ct,)) = owner_cookie else {
                let msg = format!(
                    "挂载所属管理员尚未绑定 {} 网盘 CK，无法自动创建分享链接（源文件保持不动）",
                    src.provider
                );
                if let Err(e) = playback::mark_share_failed(
                    &state.pool,
                    strm_file_id,
                    &msg,
                    attempts,
                    playback::share_backoff_secs(attempts),
                )
                .await
                {
                    tracing::warn!("写入 STRM 分享失败状态出错 #{strm_file_id}：{e}");
                }
                playback::record_play(
                    &state.pool,
                    user_id,
                    &username,
                    None,
                    Some(strm_file_id),
                    &title,
                    &src.provider,
                    &client,
                    "failed",
                    &msg,
                    &ip,
                    &user_agent,
                )
                .await;
                return Err(ApiError::bad_request(msg));
            };
            let owner_plain = cloud::decrypt_cookie(&state.config.ck_secret, &owner_ct)?;
            match cloud_transfer::create_share(
                state.config.cloud_driver_mock,
                &src.provider,
                &owner_plain,
                &src.remote_file_id,
                &src.remote_pickcode,
                &src.remote_name,
            )
            .await
            {
                Ok(share) => {
                    if let Err(e) = playback::mark_share_ready(
                        &state.pool,
                        strm_file_id,
                        &share.share_url,
                        &share.access_code,
                    )
                    .await
                    {
                        tracing::warn!("写入 STRM 分享就绪状态出错 #{strm_file_id}：{e}");
                    }
                    (share.share_url, share.access_code)
                }
                Err(e) => {
                    let msg = e.user_message().to_string();
                    let backoff = playback::share_backoff_secs(attempts);
                    if let Err(e2) = playback::mark_share_failed(
                        &state.pool,
                        strm_file_id,
                        &msg,
                        attempts,
                        backoff,
                    )
                    .await
                    {
                        tracing::warn!("写入 STRM 分享失败状态出错 #{strm_file_id}：{e2}");
                    }
                    playback::record_play(
                        &state.pool,
                        user_id,
                        &username,
                        None,
                        Some(strm_file_id),
                        &title,
                        &src.provider,
                        &client,
                        "failed",
                        &format!("自动创建分享失败：{msg}"),
                        &ip,
                        &user_agent,
                    )
                    .await;
                    // 分享失败只做退避冷却后重试：不降级、不走管理员账号流量，也不改动管理员网盘里的文件与已有分享
                    return Ok(retry_later_response(
                        backoff,
                        &format!("网盘分享创建失败，稍后自动重试（{msg}）"),
                    ));
                }
            }
        }
    };

    // 2) 转存前需要用户自己的网盘 CK
    let Some(plain_cookie) = plain_cookie.as_deref() else {
        playback::record_play(
            &state.pool,
            user_id,
            &username,
            None,
            Some(strm_file_id),
            &title,
            &src.provider,
            &client,
            "failed",
            &format!("用户未绑定 {} 网盘 CK", src.provider),
            &ip,
            &user_agent,
        )
        .await;
        return Err(ApiError::bad_request(format!(
            "请先在「网盘账号」绑定 {} 网盘 CK，才能通过自己的网盘 302 播放",
            src.provider
        )));
    };

    // 3) 原子抢占转存权（避免并发播放重复转存出多份无法清理的副本），再转存分享（分享未生效时短等待重试）
    let receipt = playback::find_strm_receipt(&state.pool, user_id, strm_file_id).await?;
    let (remote_file_id, remote_pickcode, transfer_note) = match receipt {
        Some((st, fid, pc))
            if st != "cleaned" && !fid.is_empty() && receipt_provider_matches =>
        {
            (fid, pc, "复用已有网盘副本".to_string())
        }
        _ => {
            let claimed =
                playback::claim_strm_receipt(&state.pool, user_id, strm_file_id, &src.provider)
                    .await?;
            if !claimed {
                playback::record_play(
                    &state.pool,
                    user_id,
                    &username,
                    None,
                    Some(strm_file_id),
                    &title,
                    &src.provider,
                    &client,
                    "failed",
                    "用户网盘副本正在由其他请求转存中，稍后自动重试",
                    &ip,
                    &user_agent,
                )
                .await;
                return Ok(retry_later_response(
                    5,
                    "你的网盘副本正在准备中，请稍后重试（播放器会自动重试）",
                ));
            }
            let mut last_err: Option<ApiError> = None;
            let mut transferred = None;
            for attempt in 0..SHARE_WAIT_ATTEMPTS {
                match cloud_transfer::transfer_share(
                    state.config.cloud_driver_mock,
                    &src.provider,
                    plain_cookie,
                    &share_url,
                    &access_code,
                )
                .await
                {
                    Ok(r) => {
                        transferred = Some(r);
                        break;
                    }
                    Err(e) => {
                        let pending = cloud_transfer::is_share_pending_error(e.user_message());
                        last_err = Some(e);
                        if !pending || attempt + 1 >= SHARE_WAIT_ATTEMPTS {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(SHARE_WAIT_MS)).await;
                    }
                }
            }
            let Some(result) = transferred else {
                let e = last_err
                    .unwrap_or_else(|| ApiError::BadGateway("自动转存失败".to_string()));
                let msg = e.user_message().to_string();
                if let Err(e2) =
                    playback::release_strm_receipt_claim(&state.pool, user_id, strm_file_id).await
                {
                    tracing::warn!("释放 STRM 转存占位失败：{e2}");
                }
                if cloud_transfer::is_share_pending_error(&msg) {
                    let wait = 20i64;
                    if let Err(e2) = playback::mark_share_pending(
                        &state.pool,
                        strm_file_id,
                        &msg,
                        wait,
                    )
                    .await
                    {
                        tracing::warn!("写入 STRM 分享 pending 状态出错 #{strm_file_id}：{e2}");
                    }
                    playback::record_play(
                        &state.pool,
                        user_id,
                        &username,
                        None,
                        Some(strm_file_id),
                        &title,
                        &src.provider,
                        &client,
                        "failed",
                        &format!("分享链接尚未生效：{msg}"),
                        &ip,
                        &user_agent,
                    )
                    .await;
                    return Ok(retry_later_response(
                        wait,
                        "网盘分享链接尚未生效，请稍后重试（播放器会自动重试）",
                    ));
                }
                playback::record_play(
                    &state.pool,
                    user_id,
                    &username,
                    None,
                    Some(strm_file_id),
                    &title,
                    &src.provider,
                    &client,
                    "failed",
                    &format!("自动转存失败：{msg}"),
                    &ip,
                    &user_agent,
                )
                .await;
                return Err(e);
            };
            playback::upsert_strm_receipt(
                &state.pool,
                user_id,
                strm_file_id,
                &src.provider,
                &result.remote_file_id,
                &result.remote_name,
                &result.remote_pickcode,
            )
            .await?;
            (
                result.remote_file_id,
                result.remote_pickcode,
                "已用用户网盘自动转存分享链接".to_string(),
            )
        }
    };
    // 转存成功说明分享已生效：若此前处于 pending，恢复为 ready
    if src.share_state == "pending" {
        let _ = playback::mark_share_ready(&state.pool, strm_file_id, &share_url, &access_code).await;
    }

    // 4) 用用户自己的 CK 换取最新直链 → 302
    let info = match cloud_transfer::play_url(
        state.config.cloud_driver_mock,
        &src.provider,
        plain_cookie,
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
                None,
                Some(strm_file_id),
                &title,
                &src.provider,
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
        None,
        Some(strm_file_id),
        &title,
        &src.provider,
        &client,
        "played",
        &format!("{transfer_note}，302 跳转到用户网盘直链"),
        &ip,
        &user_agent,
    )
    .await;
    redirect_response(&info.url)
}

/// 标记某条 STRM 资源已看完（只更新当前用户自己的网盘副本收据）。
pub async fn strm_watched(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(strm_file_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;
    let changed =
        playback::mark_strm_receipt_status(&state.pool, actor.id, strm_file_id, "watched").await?;
    if !changed {
        return Err(ApiError::bad_request(
            "还没有你自己的网盘副本（请先播放一次，或副本已清理）",
        ));
    }
    Ok(Json(json!({ "ok": true, "status": "watched" })))
}

/// 看完清理：只删除当前用户自己网盘里的副本（用用户自己的 CK + 用户自己的副本标识）；
/// 管理员网盘的源文件、其他用户的副本一律不动。
pub async fn strm_cleanup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(strm_file_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;
    let Some(src) = playback::load_strm_source(&state.pool, strm_file_id).await? else {
        return Err(ApiError::not_found("STRM 记录不存在"));
    };
    let Some((status, remote_file_id, _pickcode)) =
        playback::find_strm_receipt(&state.pool, actor.id, strm_file_id).await?
    else {
        return Err(ApiError::bad_request("还没有你自己的网盘副本，无需清理"));
    };
    if status == "cleaned" || remote_file_id.trim().is_empty() {
        return Err(ApiError::bad_request("你网盘里的该副本已清理或不存在"));
    }
    // 安全保护之一：副本收据的网盘类型必须与 STRM 记录的网盘一致
    if let Some(receipt_provider) =
        playback::find_strm_receipt_provider(&state.pool, actor.id, strm_file_id).await?
    {
        if !receipt_provider.trim().is_empty() && receipt_provider != src.provider {
            return Err(ApiError::bad_request(
                "副本收据的网盘类型与 STRM 记录不一致，已拒绝清理",
            ));
        }
    }
    // 安全保护：要删除的必须是用户自己的副本，绝不能等于管理员网盘里的源文件标识
    if !src.remote_file_id.trim().is_empty()
        && remote_file_id.trim() == src.remote_file_id.trim()
    {
        return Err(ApiError::bad_request(
            "检测到副本标识与管理员的源文件相同，为保护管理员网盘已拒绝清理",
        ));
    }
    let cookie: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(actor.id)
    .bind(&src.provider)
    .fetch_optional(&state.pool)
    .await?;
    let Some((ciphertext,)) = cookie else {
        return Err(ApiError::bad_request(format!(
            "请先绑定 {} 网盘 CK，才能清理你自己网盘里的副本",
            src.provider
        )));
    };
    let plain_cookie = cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;
    cloud_transfer::delete_file(
        state.config.cloud_driver_mock,
        &src.provider,
        &plain_cookie,
        &remote_file_id,
    )
    .await?;
    playback::mark_strm_receipt_status(&state.pool, actor.id, strm_file_id, "cleaned").await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "play.strm_cleanup",
        "strm",
        &strm_file_id.to_string(),
        &format!(
            "看完清理：删除本人 {} 网盘里的 STRM 副本（管理员源文件保持不动）",
            src.provider
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "ok": true,
        "status": "cleaned",
        "remote_deleted": true,
        "provider": src.provider,
        "admin_source_untouched": true
    })))
}

// ============================ 分享预热 / 分享方式管理（管理员） ============================

/// 手动预热某个 STRM 同步任务的分享链接（仅 strm:manage）。刮削 / 同步完成时也会自动预热；
/// 已就绪（已有分享缓存）的记录不会重复创建分享。
pub async fn prewarm_strm_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let job = crate::strm::load_job(&state.pool, job_id).await?;
    let (prewarmed, failed) = playback::prewarm_job_shares(
        &state.pool,
        &state.config.ck_secret,
        state.config.cloud_driver_mock,
        job_id,
        20,
        true,
    )
    .await;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.prewarm_share",
        "strm_job",
        &job_id.to_string(),
        &format!(
            "预热 STRM 同步「{}」的分享链接：新生成 {prewarmed}，失败 {failed}（已就绪的不重复创建）",
            job.name
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(
        json!({ "ok": true, "prewarmed": prewarmed, "failed": failed }),
    ))
}
