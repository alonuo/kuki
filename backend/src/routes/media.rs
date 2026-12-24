use std::collections::HashSet;

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    audit, auth, cloud,
    error::ApiError,
    models::{FetchResp, MediaDto, MediaRow},
    AppState,
};

#[derive(Deserialize)]
pub struct ListMediaQuery {
    #[serde(default)]
    include_secret: bool,
}

#[derive(Deserialize)]
pub struct CreateMediaReq {
    title: String,
    #[serde(default)]
    category: String,
    provider: String,
    share_url: String,
    #[serde(default)]
    access_code: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    poster_url: String,
}

#[derive(Deserialize)]
pub struct UpdateMediaReq {
    title: Option<String>,
    category: Option<String>,
    provider: Option<String>,
    share_url: Option<String>,
    access_code: Option<String>,
    description: Option<String>,
    poster_url: Option<String>,
}

const MEDIA_COLS: &str = "id, title, category, provider, share_url, access_code, description, poster_url, created_at, updated_at";

fn clean_title(title: &str) -> Result<String, ApiError> {
    let title = title.trim().to_string();
    let len = title.chars().count();
    if len == 0 || len > 120 {
        return Err(ApiError::bad_request("标题长度需为 1-120 个字符"));
    }
    Ok(title)
}

fn clean_category(category: &str) -> Result<String, ApiError> {
    let category = category.trim().to_string();
    if category.chars().count() > 40 {
        return Err(ApiError::bad_request("分类不能超过 40 个字符"));
    }
    Ok(category)
}

fn clean_url(url: &str, label: &str, allow_empty: bool) -> Result<String, ApiError> {
    let url = url.trim().to_string();
    if url.is_empty() && allow_empty {
        return Ok(url);
    }
    if url.is_empty() {
        return Err(ApiError::bad_request(format!("{label}不能为空")));
    }
    let valid = (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 1024
        && !url.chars().any(|c| c.is_whitespace());
    if !valid {
        return Err(ApiError::bad_request(format!(
            "{label}需为 http(s) 开头的合法链接"
        )));
    }
    Ok(url)
}

fn clean_access_code(code: &str) -> Result<String, ApiError> {
    let code = code.trim().to_string();
    if code.chars().count() > 32 {
        return Err(ApiError::bad_request("提取码不能超过 32 个字符"));
    }
    Ok(code)
}

fn clean_description(description: &str) -> Result<String, ApiError> {
    let description = description.trim().to_string();
    if description.chars().count() > 1000 {
        return Err(ApiError::bad_request("简介不能超过 1000 个字符"));
    }
    Ok(description)
}

fn to_dto(
    row: MediaRow,
    can_fetch: bool,
    include_secret: bool,
    receipt_status: Option<String>,
    remote_name: Option<String>,
) -> MediaDto {
    MediaDto {
        id: row.id,
        title: row.title,
        category: row.category,
        provider: row.provider,
        description: row.description,
        poster_url: row.poster_url,
        created_at: row.created_at,
        updated_at: row.updated_at,
        can_fetch,
        share_url: include_secret.then_some(row.share_url),
        access_code: include_secret.then_some(row.access_code),
        receipt_status,
        remote_name,
    }
}

async fn bound_providers(pool: &sqlx::PgPool, user_id: i64) -> Result<HashSet<String>, ApiError> {
    let rows: Vec<(String,)> = sqlx::query_as("SELECT provider FROM cloud_accounts WHERE user_id = $1")
        .bind(user_id)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|(provider,)| provider).collect())
}

pub(crate) async fn load_media_row(pool: &sqlx::PgPool, id: i64) -> Result<MediaRow, ApiError> {
    let sql = format!("SELECT {MEDIA_COLS} FROM media_resources WHERE id = $1");
    let row: Option<MediaRow> = sqlx::query_as(&sql).bind(id).fetch_optional(pool).await?;
    row.ok_or_else(|| ApiError::not_found("资源不存在"))
}

pub async fn list_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListMediaQuery>,
) -> Result<Json<Vec<MediaDto>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;

    // 只有拥有 media:manage 的管理员才能让列表带上分享链接/提取码
    let include_secret = query.include_secret && actor.has("media:manage");
    let bound = bound_providers(&state.pool, actor.id).await?;

    let sql = format!("SELECT {MEDIA_COLS} FROM media_resources ORDER BY id DESC LIMIT 500");
    let rows: Vec<MediaRow> = sqlx::query_as(&sql).fetch_all(&state.pool).await?;
    let receipt_rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT media_id, status, remote_name FROM user_media_receipts WHERE user_id = $1",
    )
    .bind(actor.id)
    .fetch_all(&state.pool)
    .await?;
    let receipts: std::collections::HashMap<i64, (String, String)> = receipt_rows
        .into_iter()
        .map(|(media_id, status, remote_name)| (media_id, (status, remote_name)))
        .collect();

    let items = rows
        .into_iter()
        .map(|row| {
            let can_fetch = bound.contains(&row.provider);
            let (receipt_status, remote_name) = match receipts.get(&row.id) {
                Some((status, remote_name)) => (
                    Some(status.clone()),
                    if remote_name.is_empty() {
                        None
                    } else {
                        Some(remote_name.clone())
                    },
                ),
                None => (None, None),
            };
            to_dto(row, can_fetch, include_secret, receipt_status, remote_name)
        })
        .collect();
    Ok(Json(items))
}

pub async fn create_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateMediaReq>,
) -> Result<Json<MediaDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:manage")?;

    let title = clean_title(&body.title)?;
    let category = clean_category(&body.category)?;
    let provider = cloud::validate_provider(&body.provider)?;
    let share_url = clean_url(&body.share_url, "分享链接", false)?;
    let access_code = clean_access_code(&body.access_code)?;
    let description = clean_description(&body.description)?;
    let poster_url = clean_url(&body.poster_url, "海报链接", true)?;

    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO media_resources (title, category, provider, share_url, access_code, description, poster_url, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
    )
    .bind(&title)
    .bind(&category)
    .bind(provider)
    .bind(&share_url)
    .bind(&access_code)
    .bind(&description)
    .bind(&poster_url)
    .bind(actor.id)
    .fetch_one(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.create",
        "media",
        &id.to_string(),
        &format!("发布资源《{title}》（{provider}）"),
        &audit::client_ip(&headers),
    )
    .await;

    let row = load_media_row(&state.pool, id).await?;
    Ok(Json(to_dto(row, true, true, None, None)))
}

pub async fn update_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateMediaReq>,
) -> Result<Json<MediaDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:manage")?;

    let existing = load_media_row(&state.pool, id).await?;
    let title = match body.title {
        Some(value) => clean_title(&value)?,
        None => existing.title,
    };
    let category = match body.category {
        Some(value) => clean_category(&value)?,
        None => existing.category,
    };
    let new_provider = match body.provider {
        Some(value) => Some(cloud::validate_provider(&value)?.to_string()),
        None => None,
    };
    if let Some(np) = &new_provider {
        if *np != existing.provider {
            let (active,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM user_media_receipts \
                 WHERE media_id = $1 AND remote_file_id <> '' AND status <> 'cleaned'",
            )
            .bind(id)
            .fetch_one(&state.pool)
            .await?;
            if active > 0 {
                return Err(ApiError::bad_request(
                    "该资源仍有用户网盘中的有效副本，不能修改网盘类型（避免清理时删错网盘文件）；请先让用户清理副本，或新建资源",
                ));
            }
        }
    }
    let provider = match new_provider {
        Some(v) => v,
        None => existing.provider,
    };
    let share_url = match body.share_url {
        Some(value) => clean_url(&value, "分享链接", false)?,
        None => existing.share_url,
    };
    let access_code = match body.access_code {
        Some(value) => clean_access_code(&value)?,
        None => existing.access_code,
    };
    let description = match body.description {
        Some(value) => clean_description(&value)?,
        None => existing.description,
    };
    let poster_url = match body.poster_url {
        Some(value) => clean_url(&value, "海报链接", true)?,
        None => existing.poster_url,
    };

    sqlx::query(
        "UPDATE media_resources SET title = $1, category = $2, provider = $3, share_url = $4, \
         access_code = $5, description = $6, poster_url = $7, updated_at = now() WHERE id = $8",
    )
    .bind(&title)
    .bind(&category)
    .bind(&provider)
    .bind(&share_url)
    .bind(&access_code)
    .bind(&description)
    .bind(&poster_url)
    .bind(id)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.update",
        "media",
        &id.to_string(),
        &format!("更新资源《{title}》（{provider}）"),
        &audit::client_ip(&headers),
    )
    .await;

    let row = load_media_row(&state.pool, id).await?;
    Ok(Json(to_dto(row, true, true, None, None)))
}

pub async fn delete_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:manage")?;

    let existing = load_media_row(&state.pool, id).await?;
    sqlx::query("DELETE FROM media_resources WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.delete",
        "media",
        &id.to_string(),
        &format!("删除资源《{}》（{}）", existing.title, existing.provider),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

/// 用户凭已绑定的对应网盘 CK 获取管理员发布的资源（分享链接 + 提取码）。
pub async fn fetch_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<FetchResp>, ApiError> {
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
            "请先在同账号的“网盘账号”页面绑定 {} 网盘 CK，再获取该资源",
            row.provider
        )));
    };
    // 解密校验一次，确保密钥未更换且密文可用（也作为后续接入网盘转存/直链接口的凭据入口）
    cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.fetch",
        "media",
        &id.to_string(),
        &format!("获取资源《{}》（{}）", row.title, row.provider),
        &audit::client_ip(&headers),
    )
    .await;

    Ok(Json(FetchResp {
        id: row.id,
        title: row.title,
        provider: row.provider,
        share_url: row.share_url,
        access_code: row.access_code,
    }))
}

/// 用户接收资源：校验已绑定对应网盘 CK 并解密校验后，记录“已接收”状态并返回分享信息。
pub async fn receive_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<FetchResp>, ApiError> {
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
            "请先在同账号的“网盘账号”页面绑定 {} 网盘 CK，再接收该资源",
            row.provider
        )));
    };
    cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;

    // 只写入当前用户自己的接收记录；不触碰资源本身，也不触碰管理员网盘
    sqlx::query(
        "INSERT INTO user_media_receipts (user_id, media_id, status) VALUES ($1, $2, 'received') \
         ON CONFLICT (user_id, media_id) DO UPDATE SET \
             status = 'received', received_at = now(), watched_at = NULL, cleaned_at = NULL, updated_at = now(), \
             provider = CASE WHEN user_media_receipts.status = 'cleaned' THEN '' ELSE user_media_receipts.provider END, \
             remote_file_id = CASE WHEN user_media_receipts.status = 'cleaned' THEN '' ELSE user_media_receipts.remote_file_id END, \
             remote_name = CASE WHEN user_media_receipts.status = 'cleaned' THEN '' ELSE user_media_receipts.remote_name END, \
             remote_pickcode = CASE WHEN user_media_receipts.status = 'cleaned' THEN '' ELSE user_media_receipts.remote_pickcode END, \
             transferred_at = CASE WHEN user_media_receipts.status = 'cleaned' THEN NULL ELSE user_media_receipts.transferred_at END",
    )
    .bind(actor.id)
    .bind(id)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.receive",
        "media",
        &id.to_string(),
        &format!("接收资源《{}》（{}）到自己账号", row.title, row.provider),
        &audit::client_ip(&headers),
    )
    .await;

    Ok(Json(FetchResp {
        id: row.id,
        title: row.title,
        provider: row.provider,
        share_url: row.share_url,
        access_code: row.access_code,
    }))
}

/// 标记自己已看完（仅更新当前用户的接收记录）。
pub async fn mark_watched(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;

    let row = load_media_row(&state.pool, id).await?;
    let existing: Option<(String,)> = sqlx::query_as(
        "SELECT status FROM user_media_receipts WHERE user_id = $1 AND media_id = $2",
    )
    .bind(actor.id)
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    match existing {
        None => {
            return Err(ApiError::bad_request(
                "请先接收该资源，再标记为已看完",
            ))
        }
        Some((status,)) if status == "cleaned" => {
            return Err(ApiError::bad_request(
                "该资源已清理，如需再次观看请先重新接收",
            ))
        }
        Some(_) => {}
    }

    sqlx::query(
        "UPDATE user_media_receipts SET status = 'watched', watched_at = now(), updated_at = now() \
         WHERE user_id = $1 AND media_id = $2",
    )
    .bind(actor.id)
    .bind(id)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.watched",
        "media",
        &id.to_string(),
        &format!("标记已看完《{}》", row.title),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true, "status": "watched" })))
}

/// 看完后清理：只标记/清理“当前用户自己的接收副本”，绝不删除管理员的资源或网盘内容。
/// 看完后清理：删除“当前用户自己网盘中的副本”（若曾转存），并清理本地接收记录；绝不删除管理员的资源或网盘内容。
pub async fn cleanup_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:read")?;

    let row = load_media_row(&state.pool, id).await?;
    let existing: Option<(String, String, String)> = sqlx::query_as(
        "SELECT status, remote_file_id, provider FROM user_media_receipts WHERE user_id = $1 AND media_id = $2",
    )
    .bind(actor.id)
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let (status, remote_file_id, receipt_provider) = match existing {
        None => {
            return Err(ApiError::bad_request(
                "请先转存/接收该资源，看完并标记后再清理",
            ))
        }
        Some(v) => v,
    };
    match status.as_str() {
        "watched" => {}
        "cleaned" => return Err(ApiError::bad_request("该资源已清理，无需重复清理")),
        _ => {
            return Err(ApiError::bad_request(
                "请先标记为已看完，再清理你的转存副本",
            ))
        }
    }

    // 如果用户曾把资源转存到自己的网盘，先删除“用户本人网盘中的副本”（只用当前用户自己的 CK）
    let mut remote_deleted = false;
    if !remote_file_id.is_empty() {
        if receipt_provider.trim() != row.provider {
            return Err(ApiError::bad_request(
                "副本记录的网盘类型与当前资源不一致（或无法确认），已拒绝清理以避免删错网盘文件；请重新转存该资源后再清理",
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
                "请先绑定 {} 网盘 CK，以便清理你网盘中的副本（不会影响管理员资源）",
                row.provider
            )));
        };
        let plain_cookie = cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;
        crate::cloud_transfer::delete_file(
            state.config.cloud_driver_mock,
            &row.provider,
            &plain_cookie,
            &remote_file_id,
        )
        .await?;
        remote_deleted = true;
    }

    // 仅更新当前用户自己的接收记录：
    // 1) WHERE 条件限定 user_id = 当前用户，不可能影响其他用户或管理员；
    // 2) 不执行任何 media_resources / 管理员网盘相关的删除动作。
    sqlx::query(
        "UPDATE user_media_receipts SET status = 'cleaned', cleaned_at = now(), updated_at = now() \
         WHERE user_id = $1 AND media_id = $2 AND status = 'watched'",
    )
    .bind(actor.id)
    .bind(id)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "media.cleanup",
        "media",
        &id.to_string(),
        &format!(
            "看完后清理了用户本人的副本《{}》（remote_deleted={}，不影响管理员资源与其他用户）",
            row.title, remote_deleted
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "ok": true,
        "status": "cleaned",
        "remote_deleted": remote_deleted,
        "scope": "user_receipt_only"
    })))
}
