//! 播放器对接：Emby 服务器（测试连接 / 媒体库 / 触发扫描 / 正在播放会话）、
//! Infuse / SenPlayer / Hills / 通用播放器的跳转模板，以及供外部播放器免登录使用的「签名播放链接」。

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::error::ApiError;

pub const PLAY_LINK_DEFAULT_TTL_SECS: i64 = 6 * 3600;
pub const PLAY_LINK_MIN_TTL_SECS: i64 = 300;
pub const PLAY_LINK_MAX_TTL_SECS: i64 = 7 * 24 * 3600;

// ============================ 播放器配置 ============================

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PlayerRow {
    pub provider: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub base_url: String,
    pub api_key_enc: Option<String>,
    pub deep_link_template: String,
    pub sort: i32,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlayerDto {
    pub provider: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub base_url: String,
    pub has_api_key: bool,
    pub deep_link_template: String,
    pub sort: i32,
    pub updated_at: String,
    pub is_emby: bool,
}

pub fn validate_provider(provider: &str) -> Result<&'static str, ApiError> {
    match provider.trim() {
        "emby" => Ok("emby"),
        "infuse" => Ok("infuse"),
        "senplayer" => Ok("senplayer"),
        "hills" => Ok("hills"),
        "generic" => Ok("generic"),
        _ => Err(ApiError::bad_request(
            "不支持的播放器类型（可选 emby / infuse / senplayer / hills / generic）",
        )),
    }
}

pub fn validate_base_url(raw: &str) -> Result<String, ApiError> {
    let t = raw.trim().trim_end_matches('/').to_string();
    if t.is_empty() {
        return Ok(t);
    }
    if t.len() > 512 {
        return Err(ApiError::bad_request("服务器地址过长（最多 512 字符）"));
    }
    if !(t.starts_with("http://") || t.starts_with("https://")) {
        return Err(ApiError::bad_request("服务器地址必须以 http:// 或 https:// 开头"));
    }
    Ok(t)
}

pub fn validate_template(raw: &str) -> Result<String, ApiError> {
    let t = raw.trim().to_string();
    if t.len() > 512 {
        return Err(ApiError::bad_request("跳转模板过长（最多 512 字符）"));
    }
    Ok(t)
}

pub fn to_dto(row: &PlayerRow) -> PlayerDto {
    PlayerDto {
        provider: row.provider.clone(),
        name: row.name.clone(),
        description: row.description.clone(),
        enabled: row.enabled,
        base_url: row.base_url.clone(),
        has_api_key: row
            .api_key_enc
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false),
        deep_link_template: row.deep_link_template.clone(),
        sort: row.sort,
        updated_at: row.updated_at.to_rfc3339(),
        is_emby: row.provider == "emby",
    }
}

const PLAYER_COLS: &str = "provider, name, description, enabled, base_url, api_key_enc, deep_link_template, sort, updated_at";

pub async fn list_players(pool: &PgPool) -> Result<Vec<PlayerRow>, ApiError> {
    let sql = format!("SELECT {PLAYER_COLS} FROM player_configs ORDER BY sort, provider");
    let rows: Vec<PlayerRow> = sqlx::query_as(&sql).fetch_all(pool).await?;
    Ok(rows)
}

pub async fn get_player(pool: &PgPool, provider: &str) -> Result<PlayerRow, ApiError> {
    let provider = validate_provider(provider)?;
    let sql = format!("SELECT {PLAYER_COLS} FROM player_configs WHERE provider = $1");
    let row: Option<PlayerRow> = sqlx::query_as(&sql).bind(provider).fetch_optional(pool).await?;
    row.ok_or_else(|| ApiError::not_found("播放器配置不存在"))
}

#[derive(Debug, Clone)]
pub struct PlayerUpdate {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub base_url: String,
    pub deep_link_template: String,
    pub sort: i32,
    /// None = 保持原密钥；Some("") = 清除；Some(v) = 设置（加密存储）
    pub api_key: Option<String>,
}

pub async fn update_player(
    pool: &PgPool,
    ck_secret: &str,
    provider_raw: &str,
    input: PlayerUpdate,
    actor_id: i64,
) -> Result<PlayerRow, ApiError> {
    let provider = validate_provider(provider_raw)?;
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(ApiError::bad_request("名称不能为空且最多 64 个字符"));
    }
    let description = input.description.trim();
    if description.chars().count() > 500 {
        return Err(ApiError::bad_request("说明最多 500 个字符"));
    }
    let base_url = validate_base_url(&input.base_url)?;
    let template = validate_template(&input.deep_link_template)?;
    let sort = input.sort.clamp(0, 10_000);

    let new_key_enc: Option<Option<String>> = match input.api_key.as_deref() {
        None => None,
        Some("") => Some(None),
        Some(v) => {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                Some(None)
            } else if trimmed.len() > 1024 {
                return Err(ApiError::bad_request("API Key 过长（最多 1024 字符）"));
            } else {
                Some(Some(crate::cloud::encrypt_cookie(ck_secret, trimmed)?))
            }
        }
    };

    let row: PlayerRow = match new_key_enc {
        Some(enc) => {
            let sql = format!(
                "UPDATE player_configs SET name = $2, description = $3, enabled = $4, base_url = $5, \
                 deep_link_template = $6, sort = $7, api_key_enc = $8, updated_by = $9, updated_at = now() \
                 WHERE provider = $1 RETURNING {PLAYER_COLS}"
            );
            sqlx::query_as(&sql)
                .bind(provider)
                .bind(name)
                .bind(description)
                .bind(input.enabled)
                .bind(&base_url)
                .bind(&template)
                .bind(sort)
                .bind(enc)
                .bind(actor_id)
                .fetch_one(pool)
                .await?
        }
        None => {
            let sql = format!(
                "UPDATE player_configs SET name = $2, description = $3, enabled = $4, base_url = $5, \
                 deep_link_template = $6, sort = $7, updated_by = $8, updated_at = now() \
                 WHERE provider = $1 RETURNING {PLAYER_COLS}"
            );
            sqlx::query_as(&sql)
                .bind(provider)
                .bind(name)
                .bind(description)
                .bind(input.enabled)
                .bind(&base_url)
                .bind(&template)
                .bind(sort)
                .bind(actor_id)
                .fetch_one(pool)
                .await?
        }
    };
    Ok(row)
}

// ============================ Emby 服务器对接 ============================

#[derive(Debug, Clone, Serialize)]
pub struct EmbyInfo {
    pub server_name: String,
    pub version: String,
    pub mock: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmbyLibrary {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmbySession {
    pub user_name: String,
    pub item_name: String,
    pub client: String,
    pub device_name: String,
    pub paused: bool,
}

/// 取出 Emby 配置里的 API Key（解密）；未配置时返回 400。
pub fn emby_api_key(ck_secret: &str, row: &PlayerRow) -> Result<String, ApiError> {
    match row.api_key_enc.as_deref() {
        Some(enc) if !enc.is_empty() => crate::cloud::decrypt_cookie(ck_secret, enc),
        _ => Err(ApiError::bad_request(
            "尚未配置 Emby API Key，请先在「播放器对接」中填写并保存",
        )),
    }
}

fn emby_client() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| ApiError::internal(format!("创建 HTTP 客户端失败：{e}")))
}

fn join_url(base_url: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base_url.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

async fn emby_get_json(base_url: &str, api_key: &str, path: &str) -> Result<Value, ApiError> {
    let url = join_url(base_url, path);
    let resp = emby_client()?
        .get(&url)
        .header("X-Emby-Token", api_key)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 Emby 失败：{e}")))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "Emby 返回错误 HTTP {}：{}",
            status.as_u16(),
            text.chars().take(200).collect::<String>()
        )));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text)
        .map_err(|e| ApiError::BadGateway(format!("解析 Emby 响应失败：{e}")))
}

async fn emby_post(base_url: &str, api_key: &str, path: &str) -> Result<(), ApiError> {
    let url = join_url(base_url, path);
    let resp = emby_client()?
        .post(&url)
        .header("X-Emby-Token", api_key)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 Emby 失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ApiError::BadGateway(format!(
            "Emby 返回错误 HTTP {}：{}",
            status.as_u16(),
            text.chars().take(200).collect::<String>()
        )));
    }
    Ok(())
}

/// 测试 Emby 连接：GET /System/Info。
pub async fn emby_test(mock: bool, base_url: &str, api_key: &str) -> Result<EmbyInfo, ApiError> {
    if mock {
        return Ok(EmbyInfo {
            server_name: "Emby Mock（演示）".to_string(),
            version: "4.8.0.0".to_string(),
            mock: true,
        });
    }
    if base_url.trim().is_empty() {
        return Err(ApiError::bad_request("请先填写 Emby 服务器地址"));
    }
    if api_key.trim().is_empty() {
        return Err(ApiError::bad_request("请先填写 Emby API Key"));
    }
    let val = emby_get_json(base_url, api_key, "/System/Info").await?;
    let server_name = val
        .get("ServerName")
        .and_then(|v| v.as_str())
        .unwrap_or("Emby")
        .to_string();
    let version = val
        .get("Version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Ok(EmbyInfo {
        server_name,
        version,
        mock: false,
    })
}

/// 列出 Emby 媒体库：GET /Library/VirtualFolders。
pub async fn emby_libraries(
    mock: bool,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<EmbyLibrary>, ApiError> {
    if mock {
        return Ok(vec![
            EmbyLibrary {
                name: "电影".to_string(),
                path: "/app/strm_library/电影".to_string(),
            },
            EmbyLibrary {
                name: "剧集".to_string(),
                path: "/app/strm_library/剧集".to_string(),
            },
        ]);
    }
    if base_url.trim().is_empty() {
        return Err(ApiError::bad_request("请先填写 Emby 服务器地址"));
    }
    let val = emby_get_json(base_url, api_key, "/Library/VirtualFolders").await?;
    let arr = val.as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for item in arr {
        let name = item
            .get("Name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let path = item
            .get("Locations")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !name.is_empty() {
            out.push(EmbyLibrary { name, path });
        }
    }
    Ok(out)
}

/// 触发 Emby 媒体库扫描：POST /Library/Refresh。
pub async fn emby_refresh(mock: bool, base_url: &str, api_key: &str) -> Result<String, ApiError> {
    if mock {
        return Ok("已触发 Emby 媒体库扫描（演示模式，未访问真实服务器）".to_string());
    }
    if base_url.trim().is_empty() {
        return Err(ApiError::bad_request("请先填写 Emby 服务器地址"));
    }
    emby_post(base_url, api_key, "/Library/Refresh").await?;
    Ok("已触发 Emby 媒体库扫描（POST /Library/Refresh）".to_string())
}

/// 查看 Emby 正在播放 / 活跃会话：GET /Sessions。
pub async fn emby_sessions(
    mock: bool,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<EmbySession>, ApiError> {
    if mock {
        return Ok(Vec::new());
    }
    if base_url.trim().is_empty() {
        return Err(ApiError::bad_request("请先填写 Emby 服务器地址"));
    }
    let val = emby_get_json(base_url, api_key, "/Sessions").await?;
    let arr = val.as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for s in arr {
        let user_name = s
            .get("UserName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let item_name = s
            .get("NowPlayingItem")
            .and_then(|v| v.get("Name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let client = s
            .get("Client")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let device_name = s
            .get("DeviceName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let paused = s
            .get("PlayState")
            .and_then(|v| v.get("IsPaused"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !item_name.is_empty() || !user_name.is_empty() {
            out.push(EmbySession {
                user_name,
                item_name,
                client,
                device_name,
                paused,
            });
        }
    }
    Ok(out)
}

// ============================ 签名播放链接 ============================

const HMAC_BLOCK: usize = 64;

/// HMAC-SHA256（RFC 2104），避免额外依赖；单元测试用 RFC 4231 向量校验。
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; HMAC_BLOCK];
    if key.len() > HMAC_BLOCK {
        let digest = Sha256::digest(key);
        k[..32].copy_from_slice(&digest);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0u8; HMAC_BLOCK];
    let mut opad = [0u8; HMAC_BLOCK];
    for i in 0..HMAC_BLOCK {
        ipad[i] = k[i] ^ 0x36;
        opad[i] = k[i] ^ 0x5c;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    res
}

fn play_link_key(ck_secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"user-panel-play-link-v1|");
    hasher.update(ck_secret.as_bytes());
    let out = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&out);
    key
}

#[derive(Debug, Clone, Serialize)]
pub struct PlayClaims {
    pub media_id: i64,
    pub user_id: i64,
    pub exp: i64,
}

/// 生成签名令牌：`base64url("v1.{media_id}.{user_id}.{exp}").hex(hmac_sha256)`。
pub fn sign_play_token(ck_secret: &str, media_id: i64, user_id: i64, exp: i64) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let payload = format!("v1.{media_id}.{user_id}.{exp}");
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload.as_bytes());
    let key = play_link_key(ck_secret);
    let sig = hmac_sha256(&key, payload_b64.as_bytes());
    format!("{payload_b64}.{}", hex::encode(sig))
}

/// 校验签名与有效期（不访问数据库、不查网盘）。
pub fn verify_play_token(ck_secret: &str, token: &str) -> Result<PlayClaims, ApiError> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let token = token.trim();
    let (payload_b64, sig_hex) = token
        .rsplit_once('.')
        .ok_or_else(|| ApiError::unauthorized("播放链接无效"))?;
    let key = play_link_key(ck_secret);
    let expected = hex::encode(hmac_sha256(&key, payload_b64.as_bytes()));
    if !ct_eq(expected.as_bytes(), sig_hex.as_bytes()) {
        return Err(ApiError::unauthorized("播放链接签名校验失败"));
    }
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| ApiError::unauthorized("播放链接无效"))?;
    let payload =
        String::from_utf8(payload_bytes).map_err(|_| ApiError::unauthorized("播放链接无效"))?;
    let parts: Vec<&str> = payload.split('.').collect();
    if parts.len() != 4 || parts[0] != "v1" {
        return Err(ApiError::unauthorized("播放链接无效"));
    }
    let media_id: i64 = parts[1]
        .parse()
        .map_err(|_| ApiError::unauthorized("播放链接无效"))?;
    let user_id: i64 = parts[2]
        .parse()
        .map_err(|_| ApiError::unauthorized("播放链接无效"))?;
    let exp: i64 = parts[3]
        .parse()
        .map_err(|_| ApiError::unauthorized("播放链接无效"))?;
    if Utc::now().timestamp() > exp {
        return Err(ApiError::unauthorized("播放链接已过期，请在面板重新生成"));
    }
    Ok(PlayClaims {
        media_id,
        user_id,
        exp,
    })
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// 播放链接有效期（秒）：默认 6 小时，可调但限制在 5 分钟 - 7 天。
pub fn play_link_ttl(raw: Option<i64>) -> i64 {
    match raw {
        Some(v) => v.clamp(PLAY_LINK_MIN_TTL_SECS, PLAY_LINK_MAX_TTL_SECS),
        None => PLAY_LINK_DEFAULT_TTL_SECS,
    }
}

/// 拼接签名播放链接的绝对地址（使用 APP_BASE_URL，外部播放器必须能访问该地址）。
pub fn absolute_play_url(app_base_url: &str, token: &str) -> String {
    format!(
        "{}/api/play/{}",
        app_base_url.trim_end_matches('/'),
        token
    )
}

/// 渲染播放器跳转模板：支持 `{url}`、`{encoded_url}`（URL 编码）、`{token_url}`（同 `{url}`）、`{title}`（URL 编码标题）。
pub fn render_deep_link(template: &str, play_url: &str, title: &str) -> Option<String> {
    let t = template.trim();
    if t.is_empty() {
        return None;
    }
    let encoded = percent_encode_component(play_url);
    let title_enc = percent_encode_component(title);
    Some(
        t.replace("{url}", play_url)
            .replace("{encoded_url}", &encoded)
            .replace("{token_url}", play_url)
            .replace("{title}", &title_enc),
    )
}

fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc4231_vector() {
        // RFC 4231 Test Case 2
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn play_token_roundtrip_and_tamper_detection() {
        let secret = "test-secret";
        let exp = Utc::now().timestamp() + 3600;
        let token = sign_play_token(secret, 42, 7, exp);
        let claims = verify_play_token(secret, &token).expect("verify");
        assert_eq!(claims.media_id, 42);
        assert_eq!(claims.user_id, 7);
        assert_eq!(claims.exp, exp);
        // 篡改签名 / 其他密钥 / 过期 / 乱码 都失败
        let mut tampered = token.clone();
        tampered.push('0');
        assert!(verify_play_token(secret, &tampered).is_err());
        assert!(verify_play_token("other-secret", &token).is_err());
        let expired = sign_play_token(secret, 42, 7, Utc::now().timestamp() - 10);
        assert!(verify_play_token(secret, &expired).is_err());
        assert!(verify_play_token(secret, "not-a-token").is_err());
    }

    #[test]
    fn deep_link_template_rendering() {
        let link = render_deep_link(
            "infuse://x-callback-url/play?url={encoded_url}",
            "http://panel/api/play/abc",
            "电影 A",
        )
        .unwrap();
        assert_eq!(
            link,
            "infuse://x-callback-url/play?url=http%3A%2F%2Fpanel%2Fapi%2Fplay%2Fabc"
        );
        assert_eq!(
            render_deep_link("{url}", "http://x/y", "t").unwrap(),
            "http://x/y"
        );
        let with_title = render_deep_link("app://play?u={url}&t={title}", "http://x/y", "电影 A").unwrap();
        assert!(with_title.starts_with("app://play?u=http://x/y&t="));
        assert!(render_deep_link("   ", "http://x/y", "t").is_none());
    }

    #[test]
    fn validation_helpers() {
        assert!(validate_provider("emby").is_ok());
        assert!(validate_provider("unknown").is_err());
        assert_eq!(
            validate_base_url(" http://emby:8096/ ").unwrap(),
            "http://emby:8096"
        );
        assert!(validate_base_url("ftp://x").is_err());
        assert!(validate_base_url("").is_ok());
        assert_eq!(play_link_ttl(None), PLAY_LINK_DEFAULT_TTL_SECS);
        assert_eq!(play_link_ttl(Some(10)), PLAY_LINK_MIN_TTL_SECS);
        assert_eq!(play_link_ttl(Some(999_999_999)), PLAY_LINK_MAX_TTL_SECS);
        assert_eq!(
            absolute_play_url("http://panel:3000/", "tok"),
            "http://panel:3000/api/play/tok"
        );
    }
}
