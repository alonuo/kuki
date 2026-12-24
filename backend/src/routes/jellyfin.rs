//! Jellyfin 兼容 API 网关（供手机/Jellyfin 客户端登录 Kuki 账号、浏览海报与剧集、Direct Play）。
//! 路由挂在站点根路径（/System、/Users、/Items、/Shows、/Sessions），不在 /api 下。

use std::collections::{HashMap, HashSet};

use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    audit, auth,
    error::ApiError,
    jellyfin::{self, ItemKind, JellyfinUser, MediaItem},
    AppState,
};

type QueryMap = HashMap<String, String>;

fn get_q<'a>(query: &'a QueryMap, key: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn jf_user_id(id: i64) -> String {
    auth::sha256_hex(&format!("kuki:jellyfin-user:{id}"))[..32].to_string()
}

fn parse_quoted(raw: &str, key: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let needle = format!("{key}=\"");
    let needle_lower = needle.to_ascii_lowercase();
    if let Some(pos) = lower.find(&needle_lower) {
        let start = pos + needle.len();
        let rest = &raw[start..];
        let end = rest.find('"').unwrap_or(rest.len());
        return Some(rest[..end].to_string());
    }
    let needle = format!("{key}=");
    if let Some(pos) = lower.find(&needle.to_ascii_lowercase()) {
        let start = pos + needle.len();
        let rest = raw[start..].trim_start();
        let end = rest.find([',', ' ']).unwrap_or(rest.len());
        let value = rest[..end].trim_matches('"').to_string();
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

fn emby_client_info(headers: &HeaderMap) -> (String, String) {
    let raw = headers
        .get("x-emby-authorization")
        .and_then(|v| v.to_str().ok())
        .or_else(|| headers.get("authorization").and_then(|v| v.to_str().ok()))
        .unwrap_or("");
    let client = parse_quoted(raw, "Client").unwrap_or_else(|| "Jellyfin".to_string());
    let device_id = parse_quoted(raw, "DeviceId").unwrap_or_else(|| "kuki-device".to_string());
    (device_id, client)
}

fn token_from(headers: &HeaderMap, query: &QueryMap) -> Option<String> {
    for name in ["x-emby-token", "x-mediabrowser-token"] {
        if let Some(v) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let v = v.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    for name in ["authorization", "x-emby-authorization"] {
        if let Some(raw) = headers.get(name).and_then(|v| v.to_str().ok()) {
            if let Some(t) = parse_quoted(raw, "Token") {
                return Some(t);
            }
            if let Some(rest) = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")) {
                let t = rest.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    get_q(query, "api_key")
        .or_else(|| get_q(query, "X-Emby-Token"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

async fn require_user(
    state: &AppState,
    headers: &HeaderMap,
    query: &QueryMap,
) -> Result<(JellyfinUser, String), ApiError> {
    let token = token_from(headers, query).ok_or_else(|| ApiError::unauthorized("缺少 Jellyfin 访问令牌"))?;
    let user = jellyfin::session_user(&state.pool, &token)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Jellyfin 访问令牌无效或已过期，请重新登录"))?;
    if !user.can_media {
        return Err(ApiError::forbidden("当前账号没有媒体库访问权限（media:read）"));
    }
    Ok((user, token))
}

fn server_base(state: &AppState, headers: &HeaderMap) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    if let Some(host) = host {
        let forwarded = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|s| s.trim())
            .filter(|s| *s == "http" || *s == "https");
        let scheme = forwarded.unwrap_or_else(|| {
            if state.cfg().app_base_url.starts_with("https://") {
                "https"
            } else {
                "http"
            }
        });
        return format!("{scheme}://{host}");
    }
    let cfg = state.cfg();
    let base = cfg.app_base_url.trim().trim_end_matches('/').to_string();
    if base.is_empty() {
        format!("http://127.0.0.1:{}", cfg.port)
    } else {
        base
    }
}

fn user_json(user: &JellyfinUser) -> Value {
    json!({
        "Name": user.username,
        "ServerId": jellyfin::server_id(),
        "Id": jf_user_id(user.id),
        "HasPassword": true,
        "HasConfiguredPassword": true,
        "HasConfiguredEasyPassword": false,
        "EnableAutoLogin": false,
        "Policy": {
            "IsAdministrator": user.is_admin,
            "IsDisabled": false,
            "EnableAutoLogin": false,
            "EnableRemoteAccess": true,
            "EnableAllFolders": true,
            "EnabledFolders": [],
            "EnableContentDownloading": false,
            "EnableSyncTranscoding": false,
            "EnableMediaPlayback": true,
            "EnableAudioPlaybackTranscoding": false,
            "EnableVideoPlaybackTranscoding": false,
            "EnablePlaybackRemuxing": false,
            "EnablePublicSharing": false,
            "EnableRemoteControlOfOtherUsers": false,
            "EnableSharedDeviceControl": false,
            "EnableLiveTvAccess": false,
            "EnableLiveTvManagement": false,
            "EnableUserPreferenceAccess": true,
            "BlockedTags": [],
            "AllowedTags": []
        }
    })
}

fn item_json(
    item: &MediaItem,
    lib: &jellyfin::Library,
    progress: &HashMap<String, (i64, bool)>,
) -> Value {
    let server_id = jellyfin::server_id();
    let mut tags = serde_json::Map::new();
    if let Some(tag) = &item.poster_tag {
        tags.insert("Primary".to_string(), json!(tag));
    }
    let child_count = if item.kind.is_folder() {
        Some(lib.children_of(&item.id).len())
    } else {
        None
    };
    let mut v = json!({
        "Id": item.id,
        "Name": item.name,
        "ServerId": server_id,
        "Type": item.kind.type_name(),
        "IsFolder": item.kind.is_folder(),
        "IsMissing": false,
        "SortName": item.sort_name,
        "ImageTags": Value::Object(tags),
        "BackdropImageTags": [],
    });
    if let Some(tag) = &item.poster_tag {
        v["PrimaryImageTag"] = json!(tag);
    }
    if !item.overview.is_empty() {
        v["Overview"] = json!(item.overview);
    }
    if let Some(year) = item.year {
        v["ProductionYear"] = json!(year);
    }
    if let Some(parent) = &item.parent_id {
        v["ParentId"] = json!(parent);
    }
    if item.is_playable() {
        v["MediaType"] = json!("Video");
    }
    if let Some(ct) = &item.collection_type {
        v["CollectionType"] = json!(ct);
    }
    if let Some(n) = item.index_number {
        v["IndexNumber"] = json!(n);
    }
    if let Some(n) = item.parent_index_number {
        v["ParentIndexNumber"] = json!(n);
    }
    if let Some(s) = &item.series_id {
        v["SeriesId"] = json!(s);
    }
    if let Some(s) = &item.series_name {
        v["SeriesName"] = json!(s);
    }
    if let Some(s) = &item.season_id {
        v["SeasonId"] = json!(s);
    }
    if let Some(s) = &item.season_name {
        v["SeasonName"] = json!(s);
    }
    if let Some(count) = child_count {
        v["ChildCount"] = json!(count);
    }
    let (pos, played) = progress.get(&item.id).copied().unwrap_or((0, false));
    v["UserData"] = json!({
        "PlaybackPositionTicks": pos,
        "PlayCount": if played { 1 } else { 0 },
        "IsFavorite": false,
        "Played": played,
        "Key": item.id,
        "ItemId": item.id,
    });
    v
}

fn query_result(items: Vec<Value>, total: usize, start: usize) -> Value {
    json!({
        "Items": items,
        "TotalRecordCount": total,
        "StartIndex": start,
    })
}

async fn query_items(
    state: &AppState,
    user: &JellyfinUser,
    query: &QueryMap,
    forced_parent: Option<&str>,
    forced_types: Option<&str>,
) -> Result<Value, ApiError> {
    let lib = jellyfin::load_library(state).await?;
    let progress = jellyfin::progress_map(&state.pool, user.id).await?;
    let parent = forced_parent
        .map(|s| s.to_string())
        .or_else(|| get_q(query, "parentId").map(|s| s.to_string()))
        .or_else(|| get_q(query, "ParentId").map(|s| s.to_string()));
    let types_raw = forced_types
        .map(|s| s.to_string())
        .or_else(|| get_q(query, "includeItemTypes").map(|s| s.to_string()))
        .or_else(|| get_q(query, "IncludeItemTypes").map(|s| s.to_string()));
    let include_types: HashSet<String> = types_raw
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let resume_only = get_q(query, "resumeOnly")
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(false)
        || get_q(query, "filters")
            .map(|v| v.to_ascii_lowercase().contains("isresumable"))
            .unwrap_or(false);

    let mut candidates: Vec<&MediaItem> = if let Some(pid) = parent.as_deref() {
        let parent_item = lib
            .get(pid)
            .ok_or_else(|| ApiError::not_found("Jellyfin 父级条目不存在"))?;
        match parent_item.kind {
            ItemKind::Library if pid == jellyfin::movies_library_id() => lib
                .all()
                .into_iter()
                .filter(|it| it.kind == ItemKind::Movie)
                .collect(),
            ItemKind::Library if pid == jellyfin::shows_library_id() => lib
                .all()
                .into_iter()
                .filter(|it| it.kind == ItemKind::Series)
                .collect(),
            ItemKind::Series => {
                let mut v: Vec<&MediaItem> = lib
                    .children_of(pid)
                    .into_iter()
                    .filter(|it| it.kind == ItemKind::Season)
                    .collect();
                if include_types.is_empty() || include_types.contains("episode") {
                    v.extend(
                        lib.all()
                            .into_iter()
                            .filter(|it| it.kind == ItemKind::Episode && it.series_id.as_deref() == Some(pid)),
                    );
                }
                v
            }
            ItemKind::Season => lib
                .children_of(pid)
                .into_iter()
                .filter(|it| it.kind == ItemKind::Episode)
                .collect(),
            _ => lib.children_of(pid),
        }
    } else if include_types.is_empty() {
        lib.all()
            .into_iter()
            .filter(|it| it.kind == ItemKind::Library)
            .collect()
    } else {
        lib.all().into_iter().collect()
    };

    if !include_types.is_empty() {
        candidates.retain(|it| include_types.contains(&it.kind.type_name().to_ascii_lowercase()));
    }
    if resume_only {
        candidates.retain(|it| {
            it.is_playable()
                && progress
                    .get(&it.id)
                    .map(|(pos, played)| *pos > 0 && !*played)
                    .unwrap_or(false)
        });
    }
    if let Some(term) = get_q(query, "searchTerm").filter(|s| !s.trim().is_empty()) {
        let term = term.to_lowercase();
        candidates.retain(|it| it.name.to_lowercase().contains(&term));
    }
    candidates.sort_by(|a, b| a.sort_name.cmp(&b.sort_name));
    let total = candidates.len();
    let start = get_q(query, "startIndex")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .min(total);
    let limit = get_q(query, "limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(200)
        .min(500);
    let items: Vec<Value> = candidates
        .into_iter()
        .skip(start)
        .take(limit)
        .map(|it| item_json(it, &lib, &progress))
        .collect();
    Ok(query_result(items, total, start))
}

// ============================ 系统与登录 ============================

async fn system_info_public() -> Json<Value> {
    Json(json!({
        "LocalAddress": "",
        "ServerName": "Kuki",
        "Version": jellyfin::JELLYFIN_VERSION,
        "ProductName": "Jellyfin Server",
        "OperatingSystem": "Linux",
        "Id": jellyfin::server_id(),
        "StartupWizardCompleted": true
    }))
}

async fn system_info(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_user(&state, &headers, &query).await?;
    Ok(Json(json!({
        "ServerName": "Kuki",
        "Version": jellyfin::JELLYFIN_VERSION,
        "ProductName": "Jellyfin Server",
        "Id": jellyfin::server_id(),
        "OperatingSystem": "Linux",
        "HasPendingRestart": false,
        "IsShuttingDown": false,
        "StartupWizardCompleted": true
    })))
}

async fn ping() -> &'static str {
    "Jellyfin Server"
}

async fn branding_config() -> Json<Value> {
    Json(json!({
        "LoginDisclaimer": "使用 Kuki 账号登录",
        "CustomCss": "",
        "SplashscreenEnabled": false
    }))
}

async fn users_public() -> Json<Value> {
    // 不暴露用户列表，客户端使用手动输入用户名/密码登录。
    Json(json!([]))
}

#[derive(Debug, Deserialize)]
struct LoginBody {
    #[serde(rename = "Username", alias = "username")]
    username: Option<String>,
    #[serde(rename = "Pw", alias = "pw", alias = "Password", alias = "password", default)]
    pw: Option<String>,
}

async fn authenticate_by_name(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Result<Json<Value>, ApiError> {
    let ip = audit::client_ip(&headers);
    crate::routes::auth::check_login_rate_limit(&state, &ip).await?;
    let identifier = body.username.unwrap_or_default().trim().to_string();
    let password = body.pw.unwrap_or_default();
    if identifier.is_empty() || password.is_empty() {
        return Err(ApiError::unauthorized("用户名或密码错误"));
    }
    let row = jellyfin::find_login_user(&state.pool, &identifier).await?;
    let Some((id, username, password_hash, status, is_admin, can_media)) = row else {
        audit::log(
            &state.pool,
            None,
            &identifier,
            "auth.login_failed",
            "user",
            "",
            "Jellyfin 客户端登录失败：用户不存在",
            &ip,
        )
        .await;
        return Err(ApiError::unauthorized("用户名或密码错误"));
    };
    if !auth::verify_password(&password, &password_hash) {
        audit::log(
            &state.pool,
            Some(id),
            &username,
            "auth.login_failed",
            "user",
            &id.to_string(),
            "Jellyfin 客户端登录失败：密码错误",
            &ip,
        )
        .await;
        return Err(ApiError::unauthorized("用户名或密码错误"));
    }
    if status != "active" {
        audit::log(
            &state.pool,
            Some(id),
            &username,
            "auth.login_failed",
            "user",
            &id.to_string(),
            "Jellyfin 客户端登录失败：账号已禁用",
            &ip,
        )
        .await;
        return Err(ApiError::forbidden("账号已被禁用"));
    }
    if !can_media {
        audit::log(
            &state.pool,
            Some(id),
            &username,
            "auth.login_failed",
            "user",
            &id.to_string(),
            "Jellyfin 客户端登录失败：无 media:read 权限",
            &ip,
        )
        .await;
        return Err(ApiError::forbidden("当前账号没有媒体库访问权限（media:read）"));
    }
    let (device_id, client) = emby_client_info(&headers);
    let token = jellyfin::create_session(&state.pool, id, &device_id, &client).await?;
    audit::log(
        &state.pool,
        Some(id),
        &username,
        "auth.login",
        "user",
        &id.to_string(),
        &format!("Jellyfin 客户端登录成功（{client}）"),
        &ip,
    )
    .await;
    let user = JellyfinUser {
        id,
        username,
        play_key: String::new(),
        is_admin,
        can_media,
    };
    Ok(Json(json!({
        "User": user_json(&user),
        "SessionInfo": {
            "Id": auth::random_token(32),
            "ServerId": jellyfin::server_id(),
            "UserId": jf_user_id(id),
            "UserName": user.username,
            "DeviceId": device_id,
            "DeviceName": device_id,
            "Client": client,
            "ApplicationVersion": jellyfin::JELLYFIN_VERSION,
            "IsActive": true,
            "LastActivityDate": chrono::Utc::now().to_rfc3339(),
        },
        "AccessToken": token,
        "ServerId": jellyfin::server_id(),
    })))
}

async fn users_me(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    Ok(Json(user_json(&user)))
}

async fn get_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(user_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    if user_id != jf_user_id(user.id) && !user.is_admin {
        return Err(ApiError::forbidden("不能查看其他用户"));
    }
    Ok(Json(user_json(&user)))
}

async fn user_views_path(
    state: AppState,
    headers: HeaderMap,
    query: QueryMap,
    user_id: String,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    if user_id != jf_user_id(user.id) && !user.is_admin {
        return Err(ApiError::forbidden("不能查看其他用户媒体库"));
    }
    let lib = jellyfin::load_library(&state).await?;
    let progress = jellyfin::progress_map(&state.pool, user.id).await?;
    let items = vec![
        item_json(lib.get(&jellyfin::movies_library_id()).unwrap(), &lib, &progress),
        item_json(lib.get(&jellyfin::shows_library_id()).unwrap(), &lib, &progress),
    ];
    let total = items.len();
    Ok(Json(query_result(items, total, 0)))
}

async fn user_views(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(user_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    user_views_path(state, headers, query, user_id).await
}

async fn user_views_query(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
) -> Result<Json<Value>, ApiError> {
    let user_id = get_q(&query, "userId")
        .or_else(|| get_q(&query, "UserId"))
        .unwrap_or("")
        .to_string();
    if user_id.is_empty() {
        let (user, _) = require_user(&state, &headers, &query).await?;
        return user_views_path(state, headers, query, jf_user_id(user.id)).await;
    }
    user_views_path(state, headers, query, user_id).await
}

// ============================ 媒体浏览 ============================

async fn user_items(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(user_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    if user_id != jf_user_id(user.id) && !user.is_admin {
        return Err(ApiError::forbidden("不能查看其他用户媒体库"));
    }
    Ok(Json(query_items(&state, &user, &query, None, None).await?))
}

async fn items_root(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    Ok(Json(query_items(&state, &user, &query, None, None).await?))
}

async fn user_resume(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(user_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    if user_id != jf_user_id(user.id) && !user.is_admin {
        return Err(ApiError::forbidden("不能查看其他用户媒体库"));
    }
    let mut q = query.clone();
    q.insert("resumeOnly".to_string(), "true".to_string());
    q.insert("includeItemTypes".to_string(), "Movie,Episode".to_string());
    Ok(Json(query_items(&state, &user, &q, None, None).await?))
}

async fn items_resume(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    let mut q = query.clone();
    q.insert("resumeOnly".to_string(), "true".to_string());
    q.insert("includeItemTypes".to_string(), "Movie,Episode".to_string());
    Ok(Json(query_items(&state, &user, &q, None, None).await?))
}

async fn latest_common(
    state: &AppState,
    user: &JellyfinUser,
    query: &QueryMap,
) -> Result<Json<Value>, ApiError> {
    let mut q = query.clone();
    q.insert("includeItemTypes".to_string(), "Movie,Episode".to_string());
    q.insert("limit".to_string(), get_q(query, "limit").unwrap_or("20").to_string());
    Ok(Json(query_items(state, user, &q, None, None).await?))
}

async fn user_latest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(user_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    if user_id != jf_user_id(user.id) && !user.is_admin {
        return Err(ApiError::forbidden("不能查看其他用户媒体库"));
    }
    latest_common(&state, &user, &query).await
}

async fn items_latest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    latest_common(&state, &user, &query).await
}

async fn item_detail_common(
    state: &AppState,
    user: &JellyfinUser,
    item_id: String,
) -> Result<Json<Value>, ApiError> {
    let lib = jellyfin::load_library(state).await?;
    let item = lib
        .get(&item_id)
        .ok_or_else(|| ApiError::not_found("Jellyfin 条目不存在"))?;
    let progress = jellyfin::progress_map(&state.pool, user.id).await?;
    Ok(Json(item_json(item, &lib, &progress)))
}

async fn user_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path((user_id, item_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    if user_id != jf_user_id(user.id) && !user.is_admin {
        return Err(ApiError::forbidden("不能查看其他用户媒体库"));
    }
    item_detail_common(&state, &user, item_id).await
}

async fn item_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(item_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    item_detail_common(&state, &user, item_id).await
}

async fn show_seasons(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(series_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    let mut q = query.clone();
    q.insert("parentId".to_string(), series_id.clone());
    Ok(Json(query_items(&state, &user, &q, Some(&series_id), Some("Season")).await?))
}

async fn show_episodes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(series_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    let lib = jellyfin::load_library(&state).await?;
    let parent = if let Some(season_id) = get_q(&query, "seasonId").filter(|s| !s.trim().is_empty()) {
        season_id.to_string()
    } else if let Some(season_no) = get_q(&query, "season").and_then(|s| s.parse::<i32>().ok()) {
        lib.children_of(&series_id)
            .into_iter()
            .find(|it| it.kind == ItemKind::Season && it.index_number == Some(season_no))
            .map(|it| it.id.clone())
            .unwrap_or_else(|| series_id.clone())
    } else {
        series_id.clone()
    };
    let mut q = query.clone();
    q.insert("parentId".to_string(), parent.clone());
    Ok(Json(query_items(&state, &user, &q, Some(&parent), Some("Episode")).await?))
}

// ============================ 图片 ============================

async fn serve_image(
    state: &AppState,
    item_id: &str,
) -> Result<Response, ApiError> {
    let lib = jellyfin::load_library(state).await?;
    let item = lib
        .get(item_id)
        .ok_or_else(|| ApiError::not_found("Jellyfin 条目不存在"))?;
    let Some(poster) = &item.poster else {
        return Err(ApiError::not_found("条目没有海报"));
    };
    let bytes = tokio::fs::read(poster)
        .await
        .map_err(|_| ApiError::not_found("海报文件不存在"))?;
    let content_type = match poster
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        _ => "image/jpeg",
    };
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "public, max-age=86400");
    if let Some(tag) = &item.poster_tag {
        builder = builder.header(header::ETAG, format!("\"{tag}\""));
    }
    builder
        .body(Body::from(bytes))
        .map_err(|e| ApiError::internal(format!("构造图片响应失败：{e}")))
}

async fn item_image(
    State(state): State<AppState>,
    Path((item_id, _image_type)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    serve_image(&state, &item_id).await
}

async fn item_image_index(
    State(state): State<AppState>,
    Path((item_id, _image_type, _image_index)): Path<(String, String, i32)>,
) -> Result<Response, ApiError> {
    serve_image(&state, &item_id).await
}

// ============================ 播放信息与进度 ============================

fn playback_info_json(
    state: &AppState,
    headers: &HeaderMap,
    user: &JellyfinUser,
    item: &MediaItem,
) -> Result<Value, ApiError> {
    let fid = item
        .strm_file_id
        .ok_or_else(|| ApiError::not_found("该条目没有对应的 STRM 索引，请先运行 STRM 同步"))?;
    let base = server_base(state, headers);
    let url = format!(
        "{}/api/play/u/{}/strm/{}",
        base.trim_end_matches('/'),
        user.play_key,
        fid
    );
    let streams = jellyfin::guess_media_streams(&item.remote_name);
    Ok(json!({
        "MediaSources": [{
            "Id": item.id,
            "Name": item.name,
            "Path": url,
            "Protocol": "Http",
            "Container": item.container,
            "Type": "Default",
            "IsRemote": true,
            "SupportsDirectPlay": true,
            "SupportsDirectStream": true,
            "SupportsTranscoding": false,
            "DirectStreamUrl": url,
            "MediaStreams": streams,
            "DefaultAudioStreamIndex": 1,
            "PlaySessionId": auth::random_token(32),
        }],
        "PlaySessionId": auth::random_token(32),
    }))
}

async fn playback_info_common(
    state: &AppState,
    headers: &HeaderMap,
    query: &QueryMap,
    user: &JellyfinUser,
    item_id: &str,
) -> Result<Json<Value>, ApiError> {
    let lib = jellyfin::load_library(state).await?;
    let item = lib
        .get(item_id)
        .ok_or_else(|| ApiError::not_found("Jellyfin 条目不存在"))?;
    if !item.is_playable() {
        return Err(ApiError::bad_request("该条目不是可播放的视频"));
    }
    Ok(Json(playback_info_json(state, headers, user, item)?))
}

async fn playback_info_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(item_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    playback_info_common(&state, &headers, &query, &user, &item_id).await
}

async fn playback_info_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path(item_id): Path<String>,
    Json(_body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    playback_info_common(&state, &headers, &query, &user, &item_id).await
}

async fn user_playback_info_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path((user_id, item_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    if user_id != jf_user_id(user.id) && !user.is_admin {
        return Err(ApiError::forbidden("不能播放其他用户的内容"));
    }
    playback_info_common(&state, &headers, &query, &user, &item_id).await
}

async fn user_playback_info_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Path((user_id, item_id)): Path<(String, String)>,
    Json(_body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let (user, _) = require_user(&state, &headers, &query).await?;
    if user_id != jf_user_id(user.id) && !user.is_admin {
        return Err(ApiError::forbidden("不能播放其他用户的内容"));
    }
    playback_info_common(&state, &headers, &query, &user, &item_id).await
}

fn value_to_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

async fn session_playing_common(
    state: &AppState,
    headers: &HeaderMap,
    query: &QueryMap,
    body: &Value,
    stopped: bool,
) -> Result<StatusCode, ApiError> {
    let (user, _) = require_user(state, headers, query).await?;
    let item_id = body
        .get("ItemId")
        .or_else(|| body.get("ItemID"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !item_id.is_empty() {
        let position = value_to_i64(body.get("PositionTicks"));
        let played = body
            .get("PlayedToCompletion")
            .and_then(|v| v.as_bool())
            .or_else(|| {
                if stopped {
                    body.get("Played").and_then(|v| v.as_bool())
                } else {
                    None
                }
            });
        jellyfin::upsert_progress(&state.pool, user.id, &item_id, position, played).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn playing_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    session_playing_common(&state, &headers, &query, &body, false).await
}

async fn playing_progress(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    session_playing_common(&state, &headers, &query, &body, false).await
}

async fn playing_stopped(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    session_playing_common(&state, &headers, &query, &body, true).await
}

async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<QueryMap>,
) -> Result<StatusCode, ApiError> {
    if let Some(token) = token_from(&headers, &query) {
        let _ = jellyfin::delete_session(&state.pool, &token).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn capabilities() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn playing_ping() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn jellyfin_not_found() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "Jellyfin 接口不存在或当前版本暂不支持" })),
    )
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/System/Info/Public", get(system_info_public))
        .route("/System/Info", get(system_info))
        .route("/System/Ping", get(ping))
        .route("/Branding/Configuration", get(branding_config))
        .route("/Users/Public", get(users_public))
        .route("/Users/AuthenticateByName", post(authenticate_by_name))
        .route("/Users/Me", get(users_me))
        .route("/Users/{userId}", get(get_user))
        .route("/Users/{userId}/Views", get(user_views))
        .route("/Users/{userId}/Items", get(user_items))
        .route("/Users/{userId}/Items/Resume", get(user_resume))
        .route("/Users/{userId}/Items/Latest", get(user_latest))
        .route("/Users/{userId}/Items/{itemId}", get(user_item))
        .route(
            "/Users/{userId}/Items/{itemId}/PlaybackInfo",
            get(user_playback_info_get).post(user_playback_info_post),
        )
        .route("/UserViews", get(user_views_query))
        .route("/Items", get(items_root))
        .route("/Items/Resume", get(items_resume))
        .route("/Items/Latest", get(items_latest))
        .route("/Items/{itemId}", get(item_detail))
        .route(
            "/Items/{itemId}/PlaybackInfo",
            get(playback_info_get).post(playback_info_post),
        )
        .route("/Shows/{seriesId}/Seasons", get(show_seasons))
        .route("/Shows/{seriesId}/Episodes", get(show_episodes))
        .route("/Items/{itemId}/Images/{imageType}", get(item_image))
        .route(
            "/Items/{itemId}/Images/{imageType}/{imageIndex}",
            get(item_image_index),
        )
        .route("/Sessions/Playing", post(playing_start))
        .route("/Sessions/Playing/Ping", post(playing_ping))
        .route("/Sessions/Playing/Progress", post(playing_progress))
        .route("/Sessions/Playing/Stopped", post(playing_stopped))
        .route("/Sessions/Logout", post(logout))
        .route("/Sessions/Capabilities", post(capabilities))
        .route("/Sessions/Capabilities/Full", post(capabilities))
}

fn is_jellyfin_path(path: &str) -> bool {
    const PREFIXES: [&str; 7] = [
        "/System",
        "/Branding",
        "/Users",
        "/UserViews",
        "/Items",
        "/Shows",
        "/Sessions",
    ];
    PREFIXES
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}/")))
}

/// 未实现的 Jellyfin 根路径统一返回 JSON 404，避免被前端 SPA fallback 伪装成 200 HTML。
/// 需要在 SPA fallback 之后执行，因此挂在整个根路由的最外层。
pub async fn fallback_guard(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let resp = next.run(req).await;
    if !is_jellyfin_path(&path) {
        return resp;
    }
    if path == "/System/Ping" && resp.status() == StatusCode::OK {
        return resp;
    }
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let handled = content_type.starts_with("application/json")
        || content_type.starts_with("image/");
    if resp.status() == StatusCode::OK && !handled {
        return jellyfin_not_found().await.into_response();
    }
    resp
}
