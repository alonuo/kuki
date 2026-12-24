//! 网盘转存 / 直链播放 / 删除副本驱动。
//!
//! 协议按当前公开的开源实现校准（AList / OpenList 的 115、115_share、123、123_share 驱动，
//! 115driver（SheltonZhu/115driver），elevengo（deadblue/elevengo），PowerList 的
//! 115_share / 123_share 转存实现），均为网页端接口，随官方改版可能变化：
//!
//! - 115：分享快照 `115cdn.com/webapi/share/snap`（失败回退 `webapi.115.com/share/snap`）；
//!   转存 `webapi.115.com/share/receive`（form：share_code / receive_code / file_id / cid）；
//!   列目录 `webapi.115.com/files`；下载直链 `proapi.115.com/app/chrome/downurl?t=`（m115 加密）；
//!   删除 `webapi.115.com/rb/delete`（form：fid[0]=...）。
//! - 123：全部走 `yun.123pan.com` 并附带 `signPath(path,"web","3")` 签名 query；
//!   分享列表 `b/api/share/get`；转存 `api/restful/goapi/v1/file/copy/save` + 轮询 `copy/save/get?taskID=`；
//!   个人列表 `b/api/file/list/new`；下载直链 `b/api/file/download_info`（DownloadUrl 的 params 为 base64 直链）；
//!   回收站 `b/api/file/trash`。
//!
//! 真实驱动无法在本仓库的 CI 中访问真实账号，CI 用 `CLOUD_DRIVER_MOCK=true` 覆盖完整流程。

use std::collections::HashSet;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{cloud, crypto_m115, error::ApiError, tmdb::url_encode};

const UA_115: &str = "Mozilla/5.0 115Browser/27.0.5.7";
const UA_123: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36";
const API_123_B: &str = "https://yun.123pan.com/b/api";
const API_123_SAVE: &str = "https://yun.123pan.com/api/restful/goapi/v1/file/copy/save";
const API_123_SAVE_TASK: &str = "https://yun.123pan.com/api/restful/goapi/v1/file/copy/save/get";
/// 115 转存的目标目录名（115 根目录不能直接放文件，统一落到这个目录里）
const FOLDER_115: &str = "面板转存";

fn http_client() -> Result<reqwest::Client, ApiError> {
    crate::http::client(20)
        .map(|c| c.clone())
        .map_err(|e| ApiError::internal(format!("初始化 HTTP 客户端失败：{e}")))
}

fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn api_message(body: &Value, fallback: &str) -> String {
    for key in ["error", "message", "msg", "Error", "Message"] {
        if let Some(found) = body.get(key).and_then(value_to_string) {
            if !found.is_empty() {
                return found;
            }
        }
    }
    fallback.to_string()
}

/// 115 的多数接口用 `state: true/false` 表示成功与否；缺失 state 时按成功处理。
fn is_state_ok(body: &Value) -> bool {
    match body.get("state") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|v| v != 0).unwrap_or(true),
        Some(Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => true,
    }
}

fn short_hash(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(&hasher.finalize()[..4])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferResult {
    /// 115：新文件的 fid（用于删除）；123：新文件的 FileId
    pub remote_file_id: String,
    pub remote_name: String,
    /// 115：新文件的 pickcode（用于取直链）；123 为空
    pub remote_pickcode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayInfo {
    pub url: String,
    pub expires_hint: String,
    pub mock: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareResult {
    /// 分享页链接（形如 https://115cdn.com/s/xxxx 或 https://www.123pan.com/s/xxxx.html）
    pub share_url: String,
    /// 提取码（无提取码时为空串）
    pub access_code: String,
}

/// 从分享链接中提取分享码：兼容 `https://115cdn.com/s/xxxx`、`https://www.123pan.com/s/xxxx.html` 等形态。
pub fn extract_share_code(share_url: &str) -> Result<String, ApiError> {
    let trimmed = share_url.trim();
    let path = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let path = path.split("://").nth(1).ok_or_else(|| {
        ApiError::bad_request("分享链接需为完整 URL（形如 https://.../s/xxxx）")
    })?;
    let code = path
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim_end_matches(".html")
        .trim();
    if code.is_empty()
        || code.len() > 64
        || !code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return Err(ApiError::bad_request(
            "无法从分享链接中解析分享码，请检查分享链接格式（应形如 https://.../s/xxxx）",
        ));
    }
    Ok(code.to_string())
}

/// 判断网盘返回的错误是否属于「分享链接尚未生效 / 暂时不可用」：这类错误可以等待后沿用同一分享链接重试，
/// 不应立即把分享缓存判死。
pub fn is_share_pending_error(message: &str) -> bool {
    ["分享内容为空", "分享不可用", "分享已失效", "分享不存在", "分享已取消", "提取码错误", "分享已过期"]
        .iter()
        .any(|key| message.contains(key))
}

// ============================ 对外入口 ============================

/// 转存资源分享链接到当前用户自己的网盘。
pub async fn transfer_share(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    share_url: &str,
    access_code: &str,
) -> Result<TransferResult, ApiError> {
    let provider = cloud::validate_provider(provider)?;
    let share_code = extract_share_code(share_url)?;
    if mock_driver {
        let suffix = short_hash(&format!("{provider}|{share_url}|{access_code}"));
        return Ok(TransferResult {
            remote_file_id: format!("mock-{provider}-{suffix}"),
            remote_name: format!("{provider}_转存_{suffix}.mkv"),
            remote_pickcode: format!("mock-pc-{provider}-{suffix}"),
        });
    }
    match provider {
        "115" => transfer_115(cookie, &share_code, access_code).await,
        "123" => transfer_123(cookie, &share_code, access_code).await,
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

/// 为网盘里的文件创建分享链接（STRM 资源分享：由面板用挂载所属管理员的 CK 自动创建，
/// 结果缓存到 `strm_files.share_url` / `access_code`，同一个文件只需创建一次）。
pub async fn create_share(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    remote_file_id: &str,
    remote_pickcode: &str,
    file_name: &str,
) -> Result<ShareResult, ApiError> {
    let provider = cloud::validate_provider(provider)?;
    let fid = remote_file_id.trim();
    if fid.is_empty() {
        return Err(ApiError::bad_request("缺少远端文件标识，无法创建分享链接"));
    }
    if mock_driver {
        let h = short_hash(&format!("share|{provider}|{fid}"));
        return Ok(match provider {
            "115" => ShareResult {
                share_url: format!("https://115cdn.com/s/mock{h}"),
                access_code: h[..4].to_string(),
            },
            _ => ShareResult {
                share_url: format!("https://www.123pan.com/s/mock-{h}.html"),
                access_code: String::new(),
            },
        });
    }
    match provider {
        "115" => create_share_115(cookie, fid, remote_pickcode).await,
        "123" => create_share_123(cookie, fid, file_name).await,
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

/// 远端文件元数据（123 取直链时需要 etag / s3keyFlag 等字段；115 可忽略）。
#[derive(Debug, Clone, Default)]
pub struct FileMeta {
    pub file_name: String,
    pub size: i64,
    pub etag: String,
    pub s3key_flag: String,
}

/// 为当前用户网盘中的副本获取临时播放/下载直链。
/// 为当前用户网盘中的副本获取临时播放/下载直链（不带额外元数据）。
pub async fn play_url(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    remote_file_id: &str,
    remote_pickcode: &str,
) -> Result<PlayInfo, ApiError> {
    play_url_for(mock_driver, provider, cookie, remote_file_id, remote_pickcode, None).await
}

/// 与 `play_url` 相同，但可携带远端文件元数据（STRM 同步扫描网盘目录时使用，避免再次列目录）。
pub async fn play_url_for(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    remote_file_id: &str,
    remote_pickcode: &str,
    meta: Option<&FileMeta>,
) -> Result<PlayInfo, ApiError> {
    let provider = cloud::validate_provider(provider)?;
    if remote_file_id.trim().is_empty() {
        return Err(ApiError::bad_request("缺少远端文件标识，请先转存到网盘"));
    }
    if mock_driver {
        let id = if remote_pickcode.trim().is_empty() {
            remote_file_id.trim()
        } else {
            remote_pickcode.trim()
        };
        return Ok(PlayInfo {
            url: format!("https://mock.cdn.local/{provider}/{id}/play.m3u8"),
            expires_hint: "演示直链（mock 驱动生成，非真实网盘地址）".to_string(),
            mock: true,
        });
    }
    match provider {
        "115" => {
            let pickcode = if remote_pickcode.trim().is_empty() {
                remote_file_id.trim()
            } else {
                remote_pickcode.trim()
            };
            play_115(cookie, pickcode).await
        }
        "123" => play_123(cookie, remote_file_id.trim(), meta).await,
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

/// 删除当前用户自己网盘中的副本（仅用于“看完清理”，只用当前用户自己的 CK，绝不触碰管理员网盘）。
pub async fn delete_file(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    remote_file_id: &str,
) -> Result<(), ApiError> {
    let provider = cloud::validate_provider(provider)?;
    if mock_driver || remote_file_id.trim().is_empty() {
        return Ok(());
    }
    match provider {
        "115" => delete_115(cookie, remote_file_id.trim()).await,
        "123" => delete_123(cookie, remote_file_id.trim()).await,
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

// ============================ 云端整理（建目录 / 重命名 / 移动） ============================

fn ensure_target_ready(provider: &str, value: &str, label: &str) -> Result<String, ApiError> {
    let provider = cloud::validate_provider(provider)?;
    let v = value.trim();
    if v.is_empty() {
        return Err(ApiError::bad_request(format!("{label}不能为空")));
    }
    Ok(provider.to_string())
}

/// 在指定父目录下确保存在名为 `name` 的子目录，返回目录 ID。
/// 只创建/复用目录；不会删除或覆盖任何已有文件。
pub async fn ensure_cloud_folder(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    parent_id: &str,
    name: &str,
) -> Result<String, ApiError> {
    let provider = ensure_target_ready(provider, name, "目录名称")?;
    let name = name.trim();
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err(ApiError::bad_request("目录名称不能包含路径分隔符"));
    }
    let parent = if parent_id.trim().is_empty() { "0" } else { parent_id.trim() };
    if mock_driver {
        return Ok(format!(
            "mock-dir-{}-{}",
            provider,
            short_hash(&format!("{provider}|{parent}|{name}"))
        ));
    }
    match provider.as_str() {
        "115" => {
            let client = http_client()?;
            ensure_115_folder_in(&client, cookie, parent, name).await
        }
        "123" => {
            let client = http_client()?;
            let token = token_123(cookie)?;
            ensure_123_folder_in(&client, &token, parent, name).await
        }
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

/// 重命名网盘中的单个文件。失败时源文件及其原名称保持不变。
pub async fn rename_cloud_file(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    file_id: &str,
    new_name: &str,
) -> Result<(), ApiError> {
    let provider = ensure_target_ready(provider, file_id, "远端文件 ID")?;
    let provider = ensure_target_ready(&provider, new_name, "目标文件名")?;
    let new_name = new_name.trim();
    if new_name.contains('/') || new_name.contains('\\') {
        return Err(ApiError::bad_request("目标文件名不能包含路径分隔符"));
    }
    if mock_driver {
        return Ok(());
    }
    match provider.as_str() {
        "115" => {
            let client = http_client()?;
            rename_115_file(&client, cookie, file_id.trim(), new_name).await
        }
        "123" => {
            let client = http_client()?;
            let token = token_123(cookie)?;
            rename_123_file(&client, &token, file_id.trim(), new_name).await
        }
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

/// 把网盘中已有的单个文件移动到目标目录（保留文件 ID 与分享链路）。
pub async fn move_cloud_file(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    file_id: &str,
    dest_dir_id: &str,
) -> Result<(), ApiError> {
    let provider = ensure_target_ready(provider, file_id, "远端文件 ID")?;
    let provider = ensure_target_ready(&provider, dest_dir_id, "目标目录 ID")?;
    if mock_driver {
        return Ok(());
    }
    match provider.as_str() {
        "115" => {
            let client = http_client()?;
            move_115_file(&client, cookie, file_id.trim(), dest_dir_id.trim()).await
        }
        "123" => {
            let client = http_client()?;
            let token = token_123(cookie)?;
            move_123_file(&client, &token, file_id.trim(), dest_dir_id.trim()).await
        }
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}
// ============================ 115 ============================

fn cookie_get(cookie: &str, name: &str) -> Option<String> {
    cloud::parse_cookie_pairs(cookie)
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
}


// ============================ 驱动实现（115 / 123 分模块） ============================
mod driver_115;
mod driver_123;
pub(crate) use driver_115::*;
pub(crate) use driver_123::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_share_codes_from_common_urls() {
        assert_eq!(
            extract_share_code("https://115cdn.com/s/abc123").unwrap(),
            "abc123"
        );
        assert_eq!(
            extract_share_code("https://www.123pan.com/s/xyz-789.html").unwrap(),
            "xyz-789"
        );
        assert_eq!(
            extract_share_code("https://example.com/s/code_1?password=abcd#frag").unwrap(),
            "code_1"
        );
        assert!(extract_share_code("not a url").is_err());
        assert!(extract_share_code("https://example.com/").is_err());
    }

    #[test]
    fn crc32_matches_known_vector() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn sign_123_shape() {
        let (k, v) = sign_123("/b/api/share/get", "web", "3");
        assert!(!k.is_empty() && k.chars().all(|c| c.is_ascii_digit()));
        let parts: Vec<&str> = v.split('-').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts[0].chars().all(|c| c.is_ascii_digit()));
        assert!(parts[1].chars().all(|c| c.is_ascii_digit()));
        assert!(parts[2].chars().all(|c| c.is_ascii_digit()));

        let signed = signed_url_123("https://yun.123pan.com/b/api/share/get?limit=1");
        let prefix = "https://yun.123pan.com/b/api/share/get?limit=1&";
        assert!(signed.starts_with(prefix));
        let rest = &signed[prefix.len()..];
        let (key, value) = rest.split_once('=').expect("签名应形如 key=value");
        assert!(!key.is_empty() && key.chars().all(|c| c.is_ascii_digit()));
        let sig_parts: Vec<&str> = value.split('-').collect();
        assert_eq!(sig_parts.len(), 3);
    }

    #[test]
    fn token_123_reads_bearer_from_cookie() {
        // 真实浏览器 Cookie：登录令牌在 user.123pan.cn 的 sso-token（JWT）里
        assert_eq!(
            token_123("sso-token=eyJhbGciOi.abc.def; other=1").unwrap(),
            "eyJhbGciOi.abc.def"
        );
        assert_eq!(
            token_123("authorToken=abc123; other=1").unwrap(),
            "abc123"
        );
        assert_eq!(
            token_123("authorToken=Bearer xyz; other=1").unwrap(),
            "xyz"
        );
        assert!(token_123("foo=bar").is_err());
    }

    #[test]
    fn unwraps_123_download_params() {
        let real = "https://cdn.example.com/file.m3u8?sign=1";
        let b64 = B64.encode(real.as_bytes());
        let raw = format!("https://www.123pan.com/download?params={}", url_encode(&b64));
        assert_eq!(unwrap_123_download(&raw), real);
        assert_eq!(unwrap_123_download("https://plain.example.com/x"), "https://plain.example.com/x");
    }

    #[tokio::test]
    async fn mock_transfer_play_delete_flow() {
        let tr = transfer_share(
            true,
            "115",
            "UID=1; CID=2",
            "https://115cdn.com/s/abc123",
            "a1b2",
        )
        .await
        .unwrap();
        assert!(tr.remote_file_id.starts_with("mock-115-"));
        assert!(tr.remote_name.starts_with("115_转存_"));
        assert!(tr.remote_pickcode.starts_with("mock-pc-115-"));

        let play = play_url(
            true,
            "115",
            "UID=1",
            &tr.remote_file_id,
            &tr.remote_pickcode,
        )
        .await
        .unwrap();
        assert!(play.mock);
        assert!(play.url.starts_with("https://mock.cdn.local/115/"));
        assert!(play.url.ends_with("/play.m3u8"));

        delete_file(true, "115", "UID=1", &tr.remote_file_id)
            .await
            .unwrap();

        // 相同输入得到确定性 ID；不同输入得到不同 ID
        let again = transfer_mock_determinism().await;
        assert_eq!(again.0, tr.remote_file_id);
        assert_ne!(again.1, tr.remote_file_id);
    }

    async fn transfer_mock_determinism() -> (String, String) {
        let a = transfer_share(true, "115", "c", "https://115cdn.com/s/abc123", "a1b2")
            .await
            .unwrap()
            .remote_file_id;
        let b = transfer_share(true, "115", "c", "https://115cdn.com/s/def456", "a1b2")
            .await
            .unwrap()
            .remote_file_id;
        (a, b)
    }

    #[tokio::test]
    async fn real_drivers_validate_before_network() {
        assert!(transfer_share(false, "115", "cookie", "not-a-url", "code")
            .await
            .is_err());
        assert!(play_url(false, "123", "cookie", "", "").await.is_err());
        assert!(delete_file(false, "aliyun", "cookie", "x").await.is_err());
    }

    #[test]
    fn helper_extractors() {
        assert_eq!(short_hash("abc").len(), 8);
        assert!(is_state_ok(&json!({ "state": true })));
        assert!(!is_state_ok(&json!({ "state": false })));
        assert!(is_state_ok(&json!({})));
    }

    #[test]
    fn share_pending_errors_are_classified() {
        assert!(is_share_pending_error("115 分享不可用或提取码错误：未知错误"));
        assert!(is_share_pending_error("123 分享内容为空或接口字段已调整，无法转存"));
        assert!(is_share_pending_error("115 分享已失效"));
        assert!(!is_share_pending_error("115 下载直链接口返回 HTTP 403"));
        assert!(!is_share_pending_error("Cookie 已失效"));
    }

    #[tokio::test]
    async fn mock_organize_helpers_validate_and_are_deterministic() {
        let a = ensure_cloud_folder(true, "115", "c", "0", "电影")
            .await
            .unwrap();
        let b = ensure_cloud_folder(true, "115", "c", "0", "电影")
            .await
            .unwrap();
        assert_eq!(a, b);
        assert!(a.starts_with("mock-dir-115-"));
        assert_ne!(
            a,
            ensure_cloud_folder(true, "115", "c", "1", "电影")
                .await
                .unwrap()
        );
        rename_cloud_file(true, "115", "c", "f1", "新名称.mkv")
            .await
            .unwrap();
        move_cloud_file(true, "115", "c", "f1", "d1")
            .await
            .unwrap();
        assert!(ensure_cloud_folder(true, "115", "c", "0", "").await.is_err());
        assert!(ensure_cloud_folder(true, "115", "c", "0", "a/b").await.is_err());
        assert!(rename_cloud_file(true, "115", "c", "", "x.mkv").await.is_err());
        assert!(rename_cloud_file(true, "115", "c", "f1", "a/b.mkv").await.is_err());
        assert!(move_cloud_file(true, "115", "c", "", "d1").await.is_err());
        assert!(ensure_cloud_folder(false, "aliyun", "c", "0", "x").await.is_err());
        assert!(rename_cloud_file(false, "aliyun", "c", "1", "x.mkv").await.is_err());
        assert!(move_cloud_file(false, "aliyun", "c", "1", "0").await.is_err());
    }

    #[tokio::test]
    async fn mock_create_share_is_deterministic() {
        let a = create_share(true, "115", "UID=1", "f_movie_1", "", "流浪地球.mkv")
            .await
            .unwrap();
        let b = create_share(true, "115", "UID=1", "f_movie_1", "", "流浪地球.mkv")
            .await
            .unwrap();
        assert_eq!(a.share_url, b.share_url);
        assert!(a.share_url.starts_with("https://115cdn.com/s/mock"));
        assert_eq!(a.access_code.len(), 4);
        assert_eq!(
            extract_share_code(&a.share_url).unwrap(),
            a.share_url.rsplit('/').next().unwrap()
        );
        let c = create_share(true, "123", "t", "12345", "", "x.mkv")
            .await
            .unwrap();
        assert!(c.share_url.starts_with("https://www.123pan.com/s/mock-"));
        assert!(c.share_url.ends_with(".html"));
        assert!(extract_share_code(&c.share_url).is_ok());
        assert!(create_share(true, "115", "UID=1", "", "", "").await.is_err());
        assert!(create_share(false, "aliyun", "c", "1", "", "").await.is_err());
    }
}
