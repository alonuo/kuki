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
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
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

// ============================ 115 ============================

fn cookie_get(cookie: &str, name: &str) -> Option<String> {
    cloud::parse_cookie_pairs(cookie)
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
}

/// 拉取 115 分享快照（先试 115cdn.com 的新域名，失败回退 webapi.115.com）。
async fn fetch_115_share_snap(
    client: &reqwest::Client,
    cookie: &str,
    share_code: &str,
    receive_code: &str,
) -> Result<Value, ApiError> {
    let referer = format!("https://115cdn.com/s/{share_code}?password={receive_code}&");
    let query = format!(
        "share_code={}&receive_code={}&cid=0&limit=100&offset=0&format=json&asc=0",
        url_encode(share_code),
        url_encode(receive_code)
    );
    let mut last_err = String::from("未知错误");
    for host in [
        "https://115cdn.com/webapi/share/snap",
        "https://webapi.115.com/share/snap",
    ] {
        let url = format!("{host}?{query}");
        let resp = match client
            .get(&url)
            .header("Cookie", cookie)
            .header("User-Agent", UA_115)
            .header("Referer", &referer)
            .header("Accept", "application/json;charset=UTF-8")
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("{e}");
                continue;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            last_err = format!("HTTP {}", status.as_u16());
            continue;
        }
        let body: Value = match resp.json().await {
            Ok(b) => b,
            Err(e) => {
                last_err = format!("解析响应失败：{e}");
                continue;
            }
        };
        if !is_state_ok(&body) {
            return Err(ApiError::BadGateway(format!(
                "115 分享不可用或提取码错误：{}",
                api_message(&body, "未知错误")
            )));
        }
        let has_items = body
            .pointer("/data/list")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if has_items {
            return Ok(body);
        }
        last_err = "分享内容为空".to_string();
    }
    Err(ApiError::BadGateway(format!("115 获取分享信息失败：{last_err}")))
}

async fn get_115_json(
    client: &reqwest::Client,
    url: &str,
    cookie: &str,
) -> Result<Value, ApiError> {
    let resp = client
        .get(url)
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 接口失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 接口返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 响应失败：{e}")))
}

/// 列出 115 本人网盘目录（`cid=0` 为根目录）。
async fn list_115_dir(
    client: &reqwest::Client,
    cookie: &str,
    cid: &str,
) -> Result<Vec<Value>, ApiError> {
    let url = format!(
        "https://webapi.115.com/files?aid=1&cid={}&o=user_ptime&asc=0&show_dir=1&limit=100&offset=0&snap=0&natsort=0&record_open_time=1&format=json&fc_mix=0",
        url_encode(cid)
    );
    let body = get_115_json(client, &url, cookie).await?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 读取网盘目录失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    Ok(body
        .get("data")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default())
}

/// 115 根目录下确保存在名为 `name` 的目录，返回其 cid（115 根目录不能直接放文件）。
async fn ensure_115_folder(
    client: &reqwest::Client,
    cookie: &str,
    name: &str,
) -> Result<String, ApiError> {
    if let Ok(items) = list_115_dir(client, cookie, "0").await {
        for item in &items {
            let fid = item
                .get("fid")
                .and_then(value_to_string)
                .unwrap_or_default();
            let is_dir = fid.is_empty() || fid == "0";
            if is_dir && item.get("n").and_then(value_to_string).as_deref() == Some(name) {
                if let Some(cid) = item.get("cid").and_then(value_to_string) {
                    if !cid.is_empty() && cid != "0" {
                        return Ok(cid);
                    }
                }
            }
        }
    }
    let resp = client
        .post("https://webapi.115.com/files/add")
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("pid=0&cname={}", url_encode(name)))
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 创建转存目录失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 创建转存目录返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 创建目录响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 创建转存目录失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    body.get("cid")
        .and_then(value_to_string)
        .filter(|s| !s.is_empty() && s != "0")
        .or_else(|| {
            body.pointer("/data/cid")
                .and_then(value_to_string)
                .filter(|s| !s.is_empty() && s != "0")
        })
        .ok_or_else(|| ApiError::BadGateway("115 创建目录未返回目录 ID".to_string()))
}

fn file_ids_115(items: &[Value]) -> HashSet<String> {
    items
        .iter()
        .filter_map(|item| item.get("fid").and_then(value_to_string))
        .filter(|fid| !fid.is_empty() && fid != "0")
        .collect()
}

async fn transfer_115(
    cookie: &str,
    share_code: &str,
    access_code: &str,
) -> Result<TransferResult, ApiError> {
    let client = http_client()?;
    let snap = fetch_115_share_snap(&client, cookie, share_code, access_code).await?;
    let list = snap
        .pointer("/data/list")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let first = list
        .iter()
        .find(|item| {
            let fid = item
                .get("fid")
                .and_then(value_to_string)
                .unwrap_or_default();
            !fid.is_empty() && fid != "0"
        })
        .or_else(|| list.first())
        .ok_or_else(|| ApiError::BadGateway("115 分享内容为空".to_string()))?;
    let fid = first
        .get("fid")
        .and_then(value_to_string)
        .filter(|s| !s.is_empty() && s != "0")
        .or_else(|| first.get("cid").and_then(value_to_string))
        .ok_or_else(|| ApiError::BadGateway("115 分享条目缺少文件 ID".to_string()))?;
    let name = first
        .get("n")
        .and_then(value_to_string)
        .unwrap_or_else(|| format!("115_{share_code}"));
    let sha1 = first
        .get("sha")
        .and_then(value_to_string)
        .unwrap_or_default();

    // 1) 目标目录：本人网盘根目录下的「面板转存」
    let folder_cid = ensure_115_folder(&client, cookie, FOLDER_115).await?;
    let before = list_115_dir(&client, cookie, &folder_cid)
        .await
        .map(|items| file_ids_115(&items))
        .unwrap_or_default();

    // 2) 转存（分享接收）
    let referer = format!("https://115cdn.com/s/{share_code}?password={access_code}&");
    let form = format!(
        "share_code={}&receive_code={}&file_id={}&cid={}",
        url_encode(share_code),
        url_encode(access_code),
        url_encode(&fid),
        url_encode(&folder_cid)
    );
    let resp = client
        .post("https://webapi.115.com/share/receive")
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Referer", &referer)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 转存失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 转存返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let result: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 转存响应失败：{e}")))?;
    if !is_state_ok(&result) {
        return Err(ApiError::BadGateway(format!(
            "115 转存失败：{}（Cookie 可能已失效）",
            api_message(&result, "未知错误")
        )));
    }

    // 3) 转存响应不返回新文件 ID：轮询目标目录，按 sha1 / 文件名找到新文件的 fid 与 pickcode
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let items = match list_115_dir(&client, cookie, &folder_cid).await {
            Ok(v) => v,
            Err(_) => continue,
        };
        for item in &items {
            let item_fid = item
                .get("fid")
                .and_then(value_to_string)
                .unwrap_or_default();
            if item_fid.is_empty() || item_fid == "0" || before.contains(&item_fid) {
                continue;
            }
            let item_name = item
                .get("n")
                .and_then(value_to_string)
                .unwrap_or_default();
            let item_sha = item
                .get("sha")
                .and_then(value_to_string)
                .unwrap_or_default();
            let same = (!sha1.is_empty() && item_sha.eq_ignore_ascii_case(&sha1))
                || (!item_name.is_empty() && item_name == name);
            if same {
                let pc = item
                    .get("pc")
                    .and_then(value_to_string)
                    .unwrap_or_default();
                if !pc.is_empty() {
                    return Ok(TransferResult {
                        remote_file_id: item_fid,
                        remote_name: item_name,
                        remote_pickcode: pc,
                    });
                }
            }
        }
    }
    Err(ApiError::BadGateway(
        "115 转存已提交，但在目标目录「面板转存」中未能定位到新文件（转存可能仍在处理中，请稍后重试）".to_string(),
    ))
}

async fn play_115(cookie: &str, pickcode: &str) -> Result<PlayInfo, ApiError> {
    let client = http_client()?;
    let key = crypto_m115::generate_key();
    let payload = json!({ "pickcode": pickcode }).to_string();
    let data = crypto_m115::encode(payload.as_bytes(), &key);
    let t = Utc::now().timestamp();
    let resp = client
        .post(format!("https://proapi.115.com/app/chrome/downurl?t={t}"))
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("data={}", url_encode(&data)))
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 下载直链失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 下载直链接口返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 下载直链响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 获取下载直链失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    let encoded = body
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::BadGateway("115 下载直链响应缺少加密数据".to_string()))?;
    let plain = crypto_m115::decode(encoded, &key)
        .map_err(|e| ApiError::BadGateway(format!("115 下载直链解密失败：{e}")))?;
    let info: Value = serde_json::from_slice(&plain)
        .map_err(|e| ApiError::BadGateway(format!("解析 115 下载直链明文失败：{e}")))?;
    let url = info
        .as_object()
        .and_then(|map| map.values().next())
        .and_then(|entry| {
            entry
                .pointer("/url/url")
                .and_then(|v| v.as_str())
                .or_else(|| entry.get("url").and_then(|v| v.as_str()))
        })
        .map(|s| s.to_string())
        .filter(|s| s.starts_with("http"))
        .ok_or_else(|| {
            ApiError::BadGateway(
                "115 未返回可用的下载直链（文件可能不支持直链，或接口字段已调整）".to_string(),
            )
        })?;
    Ok(PlayInfo {
        url,
        expires_hint: "115 直链有时效且可能校验来源，过期请重新获取；无法播放时请改用网盘客户端"
            .to_string(),
        mock: false,
    })
}

async fn delete_115(cookie: &str, fid: &str) -> Result<(), ApiError> {
    let client = http_client()?;
    let resp = client
        .post("https://webapi.115.com/rb/delete")
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("fid%5B0%5D={}", url_encode(fid)))
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 删除副本失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 删除副本返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 删除响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 删除用户副本失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    Ok(())
}

/// 115 创建分享：`POST webapi.115.com/share/send`（form：user_id / ignore_warn / file_ids）。
async fn create_share_115(
    cookie: &str,
    fid: &str,
    _remote_pickcode: &str,
) -> Result<ShareResult, ApiError> {
    let client = http_client()?;
    let uid = cookie_get(cookie, "UID")
        .ok_or_else(|| ApiError::bad_request("115 网盘 CK 中缺少 UID，无法自动创建分享链接"))?;
    let form = format!(
        "user_id={}&ignore_warn=1&file_ids={}",
        url_encode(&uid),
        url_encode(fid)
    );
    let resp = client
        .post("https://webapi.115.com/share/send")
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Referer", "https://115cdn.com/")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 创建分享失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 创建分享返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 创建分享响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 创建分享失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    let share_code = data
        .get("share_code")
        .and_then(value_to_string)
        .or_else(|| body.get("share_code").and_then(value_to_string))
        .unwrap_or_default();
    if share_code.trim().is_empty() {
        return Err(ApiError::BadGateway(
            "115 未返回分享码（接口可能已调整），请稍后重试或改用手工分享".to_string(),
        ));
    }
    let access_code = data
        .get("receive_code")
        .and_then(value_to_string)
        .or_else(|| body.get("receive_code").and_then(value_to_string))
        .unwrap_or_default();
    Ok(ShareResult {
        share_url: format!("https://115cdn.com/s/{}", share_code.trim()),
        access_code: access_code.trim().to_string(),
    })
}

// ============================ 123 ============================

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// 123 云盘网页端请求签名：返回 (query 名, query 值)。
/// 与 AList / PowerList 的 `signPath(path, "web", "3")` 完全一致。
fn sign_123(path: &str, os: &str, version: &str) -> (String, String) {
    const TABLE: [u8; 26] = *b"adefghlmyijnopkqrstubcvwsz";
    let random = format!("{:.0}", rand::random::<f64>() * 1e7);
    let now = Utc::now() + ChronoDuration::hours(8);
    let timestamp = now.timestamp().to_string();
    let now_str = now.format("%Y%m%d%H%M").to_string();
    let mapped: Vec<u8> = now_str.bytes().map(|b| TABLE[(b - b'0') as usize]).collect();
    let time_sign = crc32_ieee(&mapped).to_string();
    let data = format!("{timestamp}|{random}|{path}|{os}|{version}|{time_sign}");
    let data_sign = crc32_ieee(data.as_bytes()).to_string();
    (time_sign, format!("{timestamp}-{random}-{data_sign}"))
}

pub(crate) fn signed_url_123(url: &str) -> String {
    let path = {
        let after_scheme = url.split("://").nth(1).unwrap_or(url);
        let start = after_scheme.find('/').unwrap_or(after_scheme.len());
        let rest = &after_scheme[start..];
        rest.split('?').next().unwrap_or("").to_string()
    };
    let (k, v) = sign_123(&path, "web", "3");
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{k}={v}")
}

/// 从 123 云盘 CK 中取登录令牌，作为 `Authorization: Bearer`。
/// 真实浏览器登录后令牌在 `user.123pan.cn` 的 `sso-token`（JWT）；兼容旧版 `authorToken` / `accessToken`。
pub(crate) fn token_123(cookie: &str) -> Result<String, ApiError> {
    let pairs = cloud::parse_cookie_pairs(cookie);
    for name in ["sso-token", "authorToken", "accessToken"] {
        if let Some((_, value)) = pairs.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            let value = value.trim().trim_start_matches("Bearer ").trim().to_string();
            if !value.is_empty() {
                return Ok(value);
            }
        }
    }
    Err(ApiError::bad_request(
        "123 云盘 CK 中缺少登录令牌（sso-token / authorToken / accessToken），请重新从已登录的 123 云盘网页复制完整 Cookie",
    ))
}

async fn request_123(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    token: &str,
    body: Option<Value>,
) -> Result<Value, ApiError> {
    let signed = signed_url_123(url);
    let mut req = client
        .request(method, &signed)
        .header("origin", "https://yun.123pan.com")
        .header("referer", "https://yun.123pan.com/")
        .header("authorization", format!("Bearer {token}"))
        .header("user-agent", UA_123)
        .header("platform", "web")
        .header("app-version", "3")
        .header("accept", "application/json,text/plain,*/*");
    if let Some(payload) = body {
        req = req
            .header("content-type", "application/json;charset=UTF-8")
            .json(&payload);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 123 云盘接口失败：{e}")))?;
    let status = resp.status();
    if status.as_u16() == 401 {
        return Err(ApiError::BadGateway(
            "123 云盘登录令牌已失效（401），请重新绑定 CK".to_string(),
        ));
    }
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "123 云盘接口返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 123 云盘响应失败：{e}")))?;
    let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
    if code != 0 && code != 200 {
        let msg = api_message(&body, &format!("错误码 {code}"));
        return Err(ApiError::BadGateway(format!("123 云盘接口错误：{msg}")));
    }
    Ok(body)
}

/// 取 123 分享里的第一个文件条目（跳过目录）。
async fn fetch_123_share_first(
    client: &reqwest::Client,
    token: &str,
    share_code: &str,
    share_pwd: &str,
) -> Result<Value, ApiError> {
    let url = format!(
        "{API_123_B}/share/get?limit=100&next=0&orderBy=file_id&orderDirection=desc&parentFileId=0&Page=1&shareKey={}&SharePwd={}",
        url_encode(share_code),
        url_encode(share_pwd)
    );
    let body = request_123(client, reqwest::Method::GET, &url, token, None).await?;
    let list = body
        .pointer("/data/InfoList")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    list.iter()
        .find(|item| item.get("Type").and_then(|v| v.as_i64()).unwrap_or(0) != 1)
        .or_else(|| list.first())
        .cloned()
        .ok_or_else(|| {
            ApiError::BadGateway("123 分享内容为空或接口字段已调整，无法转存".to_string())
        })
}

async fn list_123_root(client: &reqwest::Client, token: &str) -> Result<Vec<Value>, ApiError> {
    let url = format!(
        "{API_123_B}/file/list/new?driveId=0&limit=100&next=0&orderBy=file_id&orderDirection=desc&parentFileId=0&trashed=false&SearchData=&Page=1&OnlyLookAbnormalFile=0&event=homeListFile&operateType=4&inDirectSpace=false"
    );
    let body = request_123(client, reqwest::Method::GET, &url, token, None).await?;
    Ok(body
        .pointer("/data/InfoList")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default())
}

async fn transfer_123(
    cookie: &str,
    share_code: &str,
    access_code: &str,
) -> Result<TransferResult, ApiError> {
    let client = http_client()?;
    let token = token_123(cookie)?;
    let item = fetch_123_share_first(&client, &token, share_code, access_code).await?;
    let file_id = item
        .get("FileId")
        .and_then(value_to_string)
        .ok_or_else(|| ApiError::BadGateway("123 分享条目缺少 FileId".to_string()))?;
    let file_name = item
        .get("FileName")
        .and_then(value_to_string)
        .unwrap_or_else(|| format!("123_{share_code}"));
    let file_size = item.get("Size").and_then(|v| v.as_i64()).unwrap_or(0);
    let etag = item
        .get("Etag")
        .and_then(value_to_string)
        .unwrap_or_default();
    let file_type = item.get("Type").and_then(|v| v.as_i64()).unwrap_or(0);
    let file_id_num: i64 = file_id.trim().parse().unwrap_or(0);

    let before: HashSet<String> = list_123_root(&client, &token)
        .await
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.get("FileId").and_then(value_to_string))
                .collect()
        })
        .unwrap_or_default();

    // 1) 提交转存任务（分享站「保存到网盘」同款 goapi copy/save）
    let mut payload = json!({
        "fileList": [{
            "fileID": file_id_num,
            "size": file_size,
            "etag": etag,
            "type": file_type,
            "parentFileID": 0,
            "fileName": file_name,
            "driveID": 0
        }],
        "shareKey": share_code,
        "currentLevel": 0,
        "superAdmin": Value::Null
    });
    if !access_code.trim().is_empty() {
        payload["sharePwd"] = Value::String(access_code.to_string());
    }
    let submit = request_123(
        &client,
        reqwest::Method::POST,
        API_123_SAVE,
        &token,
        Some(payload),
    )
    .await?;
    let task_id = submit
        .pointer("/data/taskID")
        .and_then(value_to_string)
        .or_else(|| submit.pointer("/data/taskId").and_then(value_to_string))
        .ok_or_else(|| {
            ApiError::BadGateway(format!(
                "123 转存提交未返回任务 ID：{}",
                api_message(&submit, "未知错误")
            ))
        })?;

    // 2) 轮询任务：完成后 status=2 且 errorCode=0
    let mut done = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let url = format!("{API_123_SAVE_TASK}?taskID={}", url_encode(&task_id));
        let status = request_123(&client, reqwest::Method::GET, &url, &token, None).await?;
        let error_code = status
            .pointer("/data/errorCode")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if error_code != 0 {
            let reason = status
                .pointer("/data/reason")
                .and_then(value_to_string)
                .unwrap_or_default();
            return Err(ApiError::BadGateway(format!(
                "123 转存任务失败（{error_code}）：{reason}"
            )));
        }
        if status.pointer("/data/status").and_then(|v| v.as_i64()) == Some(2) {
            done = true;
            break;
        }
    }
    if !done {
        return Err(ApiError::BadGateway(
            "123 转存任务超时未完成，请稍后重试".to_string(),
        ));
    }

    // 3) 任务不回报新文件 ID：对根目录做前后差集解析
    let after = list_123_root(&client, &token).await.unwrap_or_default();
    let mut new_item: Option<Value> = None;
    for item in after {
        let id = item
            .get("FileId")
            .and_then(value_to_string)
            .unwrap_or_default();
        if id.is_empty() || before.contains(&id) {
            continue;
        }
        let same_name =
            item.get("FileName").and_then(value_to_string).as_deref() == Some(file_name.as_str());
        if same_name {
            new_item = Some(item);
            break;
        }
        if new_item.is_none() {
            new_item = Some(item);
        }
    }
    let new_item = new_item.ok_or_else(|| {
        ApiError::BadGateway("123 转存已完成，但未能在根目录定位到新文件".to_string())
    })?;
    let new_id = new_item
        .get("FileId")
        .and_then(value_to_string)
        .unwrap_or(file_id);
    let new_name = new_item
        .get("FileName")
        .and_then(value_to_string)
        .unwrap_or(file_name);
    Ok(TransferResult {
        remote_file_id: new_id,
        remote_name: new_name,
        remote_pickcode: String::new(),
    })
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
                let value = u8::from_str_radix(hex, 16).ok()?;
                out.push(value);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// DownloadUrl 可能形如 `https://.../x?params=<base64(真实直链)>`，解包出真实直链。
fn unwrap_123_download(raw: &str) -> String {
    if let Some(idx) = raw.find("params=") {
        let rest = &raw[idx + "params=".len()..];
        let value = rest.split('&').next().unwrap_or("");
        if let Some(param) = percent_decode(value) {
            if let Ok(bytes) = B64.decode(param.trim()) {
                if let Ok(text) = String::from_utf8(bytes) {
                    if text.starts_with("http") {
                        return text;
                    }
                }
            }
        }
    }
    raw.to_string()
}

async fn play_123(
    cookie: &str,
    file_id: &str,
    meta: Option<&FileMeta>,
) -> Result<PlayInfo, ApiError> {
    let client = http_client()?;
    let token = token_123(cookie)?;
    let fid: i64 = file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let payload = if let Some(m) = meta {
        json!({
            "driveId": 0,
            "etag": m.etag,
            "fileId": fid,
            "fileName": m.file_name,
            "s3keyFlag": m.s3key_flag,
            "size": m.size,
            "type": 0
        })
    } else {
        let items = list_123_root(&client, &token).await.unwrap_or_default();
        let found = items
            .into_iter()
            .find(|i| i.get("FileId").and_then(|v| v.as_i64()) == Some(fid));
        match found {
            Some(item) => json!({
                "driveId": 0,
                "etag": item.get("Etag").and_then(value_to_string).unwrap_or_default(),
                "fileId": fid,
                "fileName": item.get("FileName").and_then(value_to_string).unwrap_or_default(),
                "s3keyFlag": item.get("S3KeyFlag").and_then(value_to_string).unwrap_or_default(),
                "size": item.get("Size").and_then(|v| v.as_i64()).unwrap_or(0),
                "type": 0
            }),
            None => json!({
                "driveId": 0,
                "etag": "",
                "fileId": fid,
                "fileName": "",
                "s3keyFlag": "",
                "size": 0,
                "type": 0
            }),
        }
    };
    let body = request_123(
        &client,
        reqwest::Method::POST,
        &format!("{API_123_B}/file/download_info"),
        &token,
        Some(payload),
    )
    .await?;
    let raw_url = body
        .pointer("/data/DownloadUrl")
        .and_then(|v| v.as_str())
        .or_else(|| body.pointer("/data/DownloadURL").and_then(|v| v.as_str()))
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::BadGateway("123 未返回可用的下载直链（接口字段可能已调整）".to_string())
        })?;
    Ok(PlayInfo {
        url: unwrap_123_download(&raw_url),
        expires_hint: "123 直链约 15 分钟有效，过期请重新获取".to_string(),
        mock: false,
    })
}

async fn delete_123(cookie: &str, file_id: &str) -> Result<(), ApiError> {
    let client = http_client()?;
    let token = token_123(cookie)?;
    let fid: i64 = file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let items = list_123_root(&client, &token).await.unwrap_or_default();
    let found = items
        .into_iter()
        .find(|i| i.get("FileId").and_then(|v| v.as_i64()) == Some(fid));
    let Some(item) = found else {
        // 根目录中已经找不到该文件：视为已删除（幂等）
        return Ok(());
    };
    let payload = json!({
        "driveId": 0,
        "operation": true,
        "fileTrashInfoList": [item]
    });
    request_123(
        &client,
        reqwest::Method::POST,
        &format!("{API_123_B}/file/trash"),
        &token,
        Some(payload),
    )
    .await?;
    Ok(())
}

/// 123 创建分享：`POST www.123pan.com/api/share/create`（JSON：shareName / expiration / fileIds / shareType）。
async fn create_share_123(
    cookie: &str,
    file_id: &str,
    file_name: &str,
) -> Result<ShareResult, ApiError> {
    let client = http_client()?;
    let token = token_123(cookie)?;
    let fid: i64 = file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let name = if file_name.trim().is_empty() {
        "STRM 资源分享"
    } else {
        file_name.trim()
    };
    let payload = json!({
        "shareName": name,
        "expiration": 0,
        "fileIds": [fid],
        "shareType": 1
    });
    let body = request_123(
        &client,
        reqwest::Method::POST,
        "https://www.123pan.com/api/share/create",
        &token,
        Some(payload),
    )
    .await?;
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    let share_key = data
        .get("ShareKey")
        .and_then(value_to_string)
        .or_else(|| data.get("shareKey").and_then(value_to_string))
        .unwrap_or_default();
    if share_key.trim().is_empty() {
        return Err(ApiError::BadGateway(
            "123 云盘未返回分享码（接口可能已调整），请稍后重试或改用手工分享".to_string(),
        ));
    }
    let pwd = data
        .get("SharePwd")
        .and_then(value_to_string)
        .or_else(|| data.get("sharePwd").and_then(value_to_string))
        .unwrap_or_default();
    Ok(ShareResult {
        share_url: format!("https://www.123pan.com/s/{}.html", share_key.trim()),
        access_code: pwd.trim().to_string(),
    })
}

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
