use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{cloud, error::ApiError, tmdb::url_encode};

// 复用 cloud_driver 的 HTTP 客户端/取值逻辑（cloud_driver 中的同类小函数为其私有副本）
fn http_client() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| ApiError::internal(format!("初始化 HTTP 客户端失败：{e}")))
}

fn value_to_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn short_hash(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(&hasher.finalize()[..4])
}

fn json_find_string(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    match value {
        serde_json::Value::Object(map) => {
            for key in keys {
                if let Some(found) = map.get(*key).and_then(value_to_string) {
                    if !found.is_empty() {
                        return Some(found);
                    }
                }
            }
            for child in map.values() {
                if let Some(found) = json_find_string(child, keys) {
                    return Some(found);
                }
            }
            None
        }
        serde_json::Value::Array(items) => items.iter().find_map(|v| json_find_string(v, keys)),
        _ => None,
    }
}

fn api_message(body: &serde_json::Value, fallback: &str) -> String {
    json_find_string(body, &["error", "msg", "message", "Message"])
        .unwrap_or_else(|| fallback.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferResult {
    pub remote_file_id: String,
    pub remote_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayInfo {
    pub url: String,
    pub expires_hint: String,
    pub mock: bool,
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
    if code.is_empty() || code.len() > 64 || !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') {
        return Err(ApiError::bad_request(
            "无法从分享链接中解析分享码，请检查分享链接格式（应形如 https://.../s/xxxx）",
        ));
    }
    Ok(code.to_string())
}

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
        });
    }
    match provider {
        "115" => transfer_115(cookie, &share_code, access_code).await,
        "123" => transfer_123(cookie, &share_code, access_code).await,
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

/// 为当前用户网盘中的副本获取临时播放/下载直链。
pub async fn play_url(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    remote_file_id: &str,
) -> Result<PlayInfo, ApiError> {
    let provider = cloud::validate_provider(provider)?;
    if remote_file_id.trim().is_empty() {
        return Err(ApiError::bad_request("缺少远端文件标识，请先转存到网盘"));
    }
    if mock_driver {
        return Ok(PlayInfo {
            url: format!(
                "https://mock.cdn.local/{provider}/{}/play.m3u8",
                remote_file_id.trim()
            ),
            expires_hint: "演示直链（mock 驱动生成，非真实网盘地址）".to_string(),
            mock: true,
        });
    }
    match provider {
        "115" => play_115(cookie, remote_file_id).await,
        "123" => play_123(cookie, remote_file_id).await,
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
    let client = http_client()?;
    match provider {
        "115" => {
            let resp = client
                .post("https://webapi.115.com/files/delete")
                .header("Cookie", cookie)
                .header("Accept", "application/json")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(format!("fid={}", url_encode(remote_file_id.trim())))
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
            let body: serde_json::Value = resp
                .json()
                .await
                .map_err(|e| ApiError::BadGateway(format!("解析 115 删除响应失败：{e}")))?;
            if body.get("state").and_then(|v| v.as_bool()) == Some(false) {
                return Err(ApiError::BadGateway(format!(
                    "115 删除用户副本失败：{}",
                    api_message(&body, "未知错误")
                )));
            }
            Ok(())
        }
        "123" => {
            let fid: i64 = remote_file_id
                .trim()
                .parse()
                .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
            let resp = client
                .post("https://www.123pan.com/api/file/delete")
                .header("Cookie", cookie)
                .header("Accept", "application/json")
                .json(&serde_json::json!({ "fileId": fid, "fileIds": [fid], "trashed": false }))
                .send()
                .await
                .map_err(|e| ApiError::BadGateway(format!("请求 123 删除副本失败：{e}")))?;
            let status = resp.status();
            if !status.is_success() {
                return Err(ApiError::BadGateway(format!(
                    "123 删除副本返回 HTTP {}（Cookie 可能已失效）",
                    status.as_u16()
                )));
            }
            let body: serde_json::Value = resp
                .json()
                .await
                .map_err(|e| ApiError::BadGateway(format!("解析 123 删除响应失败：{e}")))?;
            if let Some(code) = body.get("Code").and_then(|v| v.as_i64()) {
                if code != 0 {
                    return Err(ApiError::BadGateway(format!(
                        "123 删除用户副本失败：{}",
                        api_message(&body, &format!("错误码 {code}"))
                    )));
                }
            }
            Ok(())
        }
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

async fn transfer_115(
    cookie: &str,
    share_code: &str,
    access_code: &str,
) -> Result<TransferResult, ApiError> {
    let client = http_client()?;
    // 1) 读取分享快照，拿到第一项文件的 fid / cid（及可选 pickcode pc）
    let snap_url = format!(
        "https://webapi.115.com/share/snap?share_code={}&offset=0&limit=100&receive_code={}",
        url_encode(share_code),
        url_encode(access_code)
    );
    let snap_resp = client
        .get(&snap_url)
        .header("Cookie", cookie)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 分享快照失败：{e}")))?;
    let snap: serde_json::Value = snap_resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 分享快照失败：{e}")))?;
    if snap.get("state").and_then(|v| v.as_bool()) == Some(false) {
        return Err(ApiError::BadGateway(format!(
            "115 分享不可用或提取码错误：{}",
            api_message(&snap, "未知错误")
        )));
    }
    let list = snap
        .pointer("/data/list")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let first = list.first().ok_or_else(|| {
        ApiError::BadGateway("115 分享内容为空或接口字段已调整，无法转存".to_string())
    })?;
    let fid = first
        .get("fid")
        .and_then(value_to_string)
        .filter(|s| !s.is_empty() && s != "0");
    let file_id = fid
        .clone()
        .or_else(|| first.get("cid").and_then(value_to_string))
        .unwrap_or_else(|| "0".to_string());
    let pickcode = first
        .get("pc")
        .and_then(value_to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file_id.clone());
    let name = first
        .get("n")
        .and_then(value_to_string)
        .unwrap_or_else(|| format!("115_{share_code}"));

    // 2) 转存到本人网盘
    let receive = client
        .post("https://webapi.115.com/share/receive")
        .header("Cookie", cookie)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!(
            "share_code={}&receive_code={}&file_id={}",
            url_encode(share_code),
            url_encode(access_code),
            url_encode(&file_id)
        ))
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 转存失败：{e}")))?;
    let body: serde_json::Value = receive
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 转存响应失败：{e}")))?;
    if body.get("state").and_then(|v| v.as_bool()) == Some(false) {
        return Err(ApiError::BadGateway(format!(
            "115 转存失败：{}（Cookie 可能已失效）",
            api_message(&body, "未知错误")
        )));
    }
    Ok(TransferResult {
        remote_file_id: pickcode,
        remote_name: name,
    })
}

async fn play_115(cookie: &str, remote_file_id: &str) -> Result<PlayInfo, ApiError> {
    let client = http_client()?;
    let url = format!(
        "https://webapi.115.com/files/download?pickcode={}",
        url_encode(remote_file_id.trim())
    );
    let resp = client
        .get(&url)
        .header("Cookie", cookie)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 下载直链失败：{e}")))?;
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 下载直链响应失败：{e}")))?;
    if body.get("state").and_then(|v| v.as_bool()) == Some(false) {
        return Err(ApiError::BadGateway(format!(
            "115 获取下载直链失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    let file_url = json_find_string(&body, &["file_url", "url", "download_url"])
        .filter(|s| s.starts_with("http"))
        .ok_or_else(|| {
            ApiError::BadGateway(
                "115 未返回可用的下载直链（接口字段可能已调整，或该文件不支持直链）".to_string(),
            )
        })?;
    Ok(PlayInfo {
        url: file_url,
        expires_hint: "115 直链有时效且可能校验来源，过期请重新获取；无法播放时请改用网盘客户端"
            .to_string(),
        mock: false,
    })
}

async fn transfer_123(
    cookie: &str,
    share_code: &str,
    access_code: &str,
) -> Result<TransferResult, ApiError> {
    let client = http_client()?;
    // 1) 解析分享信息，拿到首项文件 ID
    let info_payload = serde_json::json!({ "shareKey": share_code, "SharePwd": access_code });
    let info_resp = client
        .post("https://www.123pan.com/api/share/get")
        .header("Cookie", cookie)
        .header("Accept", "application/json")
        .json(&info_payload)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 123 分享信息失败：{e}")))?;
    let body: serde_json::Value = info_resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 123 分享信息失败：{e}")))?;
    if let Some(code) = body.get("Code").and_then(|v| v.as_i64()) {
        if code != 0 {
            return Err(ApiError::BadGateway(format!(
                "123 分享不可用或提取码错误：{}",
                api_message(&body, &format!("错误码 {code}"))
            )));
        }
    }
    let list = body
        .get("Data")
        .and_then(|d| d.get("InfoList").or_else(|| d.get("FileList")))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let first = list.first().ok_or_else(|| {
        ApiError::BadGateway("123 分享内容为空或接口字段已调整，无法转存".to_string())
    })?;
    let file_id = first
        .get("FileId")
        .and_then(value_to_string)
        .unwrap_or_else(|| "0".to_string());
    let name = first
        .get("FileName")
        .and_then(value_to_string)
        .unwrap_or_else(|| format!("123_{share_code}"));

    // 2) 保存到本人网盘
    let save_payload = serde_json::json!({
        "shareKey": share_code,
        "SharePwd": access_code,
        "fileId": file_id,
        "fileIds": [file_id]
    });
    let save_resp = client
        .post("https://www.123pan.com/api/share/save")
        .header("Cookie", cookie)
        .header("Accept", "application/json")
        .json(&save_payload)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 123 转存失败：{e}")))?;
    let save: serde_json::Value = save_resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 123 转存响应失败：{e}")))?;
    if let Some(code) = save.get("Code").and_then(|v| v.as_i64()) {
        if code != 0 {
            return Err(ApiError::BadGateway(format!(
                "123 转存失败：{}（Cookie 可能已失效）",
                api_message(&save, &format!("错误码 {code}"))
            )));
        }
    }
    Ok(TransferResult {
        remote_file_id: file_id,
        remote_name: name,
    })
}

async fn play_123(cookie: &str, remote_file_id: &str) -> Result<PlayInfo, ApiError> {
    let client = http_client()?;
    let file_id: i64 = remote_file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let resp = client
        .post("https://www.123pan.com/api/file/download_info")
        .header("Cookie", cookie)
        .header("Accept", "application/json")
        .json(&serde_json::json!({ "fileId": file_id, "download": true }))
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 123 下载直链失败：{e}")))?;
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 123 下载直链响应失败：{e}")))?;
    if let Some(code) = body.get("Code").and_then(|v| v.as_i64()) {
        if code != 0 {
            return Err(ApiError::BadGateway(format!(
                "123 获取下载直链失败：{}",
                api_message(&body, &format!("错误码 {code}"))
            )));
        }
    }
    let url = json_find_string(&body, &["DownloadUrl", "downloadUrl", "Url", "url"])
        .filter(|s| s.starts_with("http"))
        .ok_or_else(|| {
            ApiError::BadGateway("123 未返回可用的下载直链（接口字段可能已调整）".to_string())
        })?;
    Ok(PlayInfo {
        url,
        expires_hint: "123 直链带有时效与鉴权，过期后请重新获取".to_string(),
        mock: false,
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_share_codes_from_common_urls() {
        assert_eq!(extract_share_code("https://115cdn.com/s/abc123").unwrap(), "abc123");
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

        let play = play_url(true, "115", "UID=1", &tr.remote_file_id).await.unwrap();
        assert!(play.mock);
        assert!(play.url.starts_with("https://mock.cdn.local/115/"));
        assert!(play.url.ends_with("/play.m3u8"));

        delete_file(true, "115", "UID=1", &tr.remote_file_id).await.unwrap();

        // 相同输入得到确定性 ID；不同输入得到不同 ID
        let again = transfer_123_mock_check().await;
        assert_eq!(again.0, tr.remote_file_id);
        assert_ne!(again.1, tr.remote_file_id);
    }

    async fn transfer_123_mock_check() -> (String, String) {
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
        assert!(transfer_share(false, "115", "cookie", "not-a-url", "code").await.is_err());
        assert!(play_url(false, "123", "cookie", "").await.is_err());
        assert!(delete_file(false, "aliyun", "cookie", "x").await.is_err());
    }

    #[test]
    fn helper_extractors() {
        let v = serde_json::json!({"data": {"nested": {"Url": "https://a/b"}}});
        assert_eq!(
            json_find_string(&v, &["Url", "url"]).unwrap(),
            "https://a/b"
        );
        assert_eq!(short_hash("abc").len(), 8);
    }
}
