use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{cloud, error::ApiError, tmdb::url_encode};

/// 网盘挂载浏览到的条目（目录或文件）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudEntry {
    pub id: String,
    pub name: String,
    pub is_dir: bool,
    pub size: i64,
    pub modified: String,
}

fn http_client() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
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

fn value_to_i64(value: &serde_json::Value) -> i64 {
    match value {
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0),
        serde_json::Value::String(s) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn entry(id: &str, name: &str, is_dir: bool, size: i64, modified: &str) -> CloudEntry {
    CloudEntry {
        id: id.to_string(),
        name: name.to_string(),
        is_dir,
        size,
        modified: modified.to_string(),
    }
}

/// 演示 / 测试用目录树（仅当 CLOUD_DRIVER_MOCK=true 且非生产环境时启用）。
fn mock_list(dir: &str) -> Vec<CloudEntry> {
    let dir = if dir.trim().is_empty() { "0" } else { dir.trim() };
    match dir {
        "0" => vec![
            entry("d_movies", "电影", true, 0, "2026-01-01 10:00:00"),
            entry("d_tv", "剧集", true, 0, "2026-01-01 10:00:00"),
            entry("f_readme", "示例说明.txt", false, 2048, "2026-01-02 09:30:00"),
        ],
        "d_movies" => vec![
            entry("f_movie_1", "流浪地球.mkv", false, 4_800_000_000, "2026-01-03 12:00:00"),
            entry("f_movie_2", "星际穿越.mkv", false, 5_200_000_000, "2026-01-04 12:00:00"),
        ],
        "d_tv" => vec![
            entry("f_tv_1", "三体.S01E01.mp4", false, 1_500_000_000, "2026-01-05 20:00:00"),
            entry("f_tv_2", "三体.S01E02.mp4", false, 1_500_000_000, "2026-01-05 20:30:00"),
        ],
        _ => vec![],
    }
}

/// 列出某个挂载网盘目录下的内容。
///
/// - `mock_driver=true`：返回固定演示目录树（开发/测试用，生产环境会被配置校验禁止）。
/// - 否则调用 115 / 123 网页端接口（使用管理员本人已绑定的 Cookie）。
///   网页端接口并非官方开放平台协议，字段可能随官方改版而变化；若解析失败会返回 502 和明确错误信息。
pub async fn list_dir(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    dir: &str,
) -> Result<Vec<CloudEntry>, ApiError> {
    let provider = cloud::validate_provider(provider)?;
    if mock_driver {
        return Ok(mock_list(dir));
    }
    match provider {
        "115" => list_115(cookie, dir).await,
        "123" => list_123(cookie, dir).await,
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

/// 115 网盘网页端文件列表接口（webapi.115.com）。
async fn list_115(cookie: &str, dir: &str) -> Result<Vec<CloudEntry>, ApiError> {
    let cid = if dir.trim().is_empty() { "0" } else { dir.trim() };
    let url = format!(
        "https://webapi.115.com/files?aid=1&cid={}&o=user_ptime&asc=0&show_dir=1&limit=100&offset=0&format=json",
        url_encode(cid)
    );
    let resp = http_client()?
        .get(&url)
        .header("Cookie", cookie)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 网盘失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 网盘返回 HTTP {}（Cookie 可能已失效或无权限）",
            status.as_u16()
        )));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 网盘响应失败：{e}")))?;

    if body.get("state").and_then(|v| v.as_bool()) == Some(false) {
        let err = body
            .get("error")
            .or_else(|| body.get("msg"))
            .or_else(|| body.get("message"))
            .and_then(value_to_string)
            .unwrap_or_else(|| "未知错误".to_string());
        return Err(ApiError::BadGateway(format!(
            "115 网盘返回错误：{err}（Cookie 可能已失效，请重新绑定）"
        )));
    }

    let items = body
        .get("data")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    Ok(items
        .into_iter()
        .map(|item| {
            let fid = item.get("fid").and_then(value_to_string).unwrap_or_default();
            let cid = item.get("cid").and_then(value_to_string).unwrap_or_default();
            // 115 中文件带 fid（非空且非 "0"），目录带 cid
            let is_file = !fid.is_empty() && fid != "0";
            CloudEntry {
                id: if is_file { fid } else { cid },
                name: item.get("n").and_then(value_to_string).unwrap_or_default(),
                is_dir: !is_file,
                size: item.get("s").map(value_to_i64).unwrap_or(0),
                modified: item
                    .get("t")
                    .and_then(value_to_string)
                    .unwrap_or_default(),
            }
        })
        .collect())
}

/// 123 云盘网页端文件列表接口（www.123pan.com）。
async fn list_123(cookie: &str, dir: &str) -> Result<Vec<CloudEntry>, ApiError> {
    let parent_id: i64 = if dir.trim().is_empty() {
        0
    } else {
        dir.trim().parse::<i64>().map_err(|_| {
            ApiError::bad_request("123 云盘的目录 ID 必须为数字（根目录为 0）")
        })?
    };
    let payload = serde_json::json!({
        "parentFileId": parent_id,
        "limit": 100,
        "next": "0",
        "orderBy": "file_name",
        "orderDirection": "asc",
        "trashed": false,
        "SearchData": ""
    });
    let resp = http_client()?
        .post("https://www.123pan.com/api/file/list/new")
        .header("Cookie", cookie)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 123 云盘失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "123 云盘返回 HTTP {}（Cookie 可能已失效或无权限）",
            status.as_u16()
        )));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 123 云盘响应失败：{e}")))?;

    if let Some(code) = body.get("Code").and_then(|v| v.as_i64()) {
        if code != 0 {
            let msg = body
                .get("Message")
                .or_else(|| body.get("message"))
                .and_then(value_to_string)
                .unwrap_or_else(|| format!("错误码 {code}"));
            return Err(ApiError::BadGateway(format!(
                "123 云盘返回错误：{msg}（Cookie 可能已失效，请重新绑定）"
            )));
        }
    }

    let items = body
        .get("Data")
        .and_then(|d| d.get("InfoList"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    Ok(items
        .into_iter()
        .map(|item| {
            let type_val = item.get("Type").map(value_to_i64).unwrap_or(0);
            // 123 云盘网页接口约定：Type=1 为目录，Type=0 为文件（如遇官方接口变化可在此单点调整）
            let is_dir = type_val == 1;
            CloudEntry {
                id: item
                    .get("FileId")
                    .and_then(value_to_string)
                    .unwrap_or_default(),
                name: item
                    .get("FileName")
                    .and_then(value_to_string)
                    .unwrap_or_default(),
                is_dir,
                size: item.get("Size").map(value_to_i64).unwrap_or(0),
                modified: item
                    .get("UpdateAt")
                    .and_then(value_to_string)
                    .unwrap_or_default(),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_driver_lists_tree() {
        let root = list_dir(true, "115", "", "0").await.unwrap();
        assert_eq!(root.len(), 3);
        assert!(root[0].is_dir);
        assert_eq!(root[0].name, "电影");

        let movies = list_dir(true, "115", "", "d_movies").await.unwrap();
        assert_eq!(movies.len(), 2);
        assert!(!movies[0].is_dir);
        assert!(movies[0].size > 0);

        let tv = list_dir(true, "123", "", "d_tv").await.unwrap();
        assert_eq!(tv.len(), 2);

        assert!(list_dir(true, "115", "", "unknown").await.unwrap().is_empty());
        assert!(list_dir(true, "aliyun", "", "0").await.is_err());
    }

    #[tokio::test]
    async fn real_driver_validates_inputs_before_network() {
        // 123 目录 ID 非数字时应在发起网络请求前直接报错
        let err = list_dir(false, "123", "authorToken=x", "not-a-number").await;
        assert!(err.is_err());
        // 不支持的网盘类型
        assert!(list_dir(false, "aliyun", "a=b", "").await.is_err());
    }

    #[test]
    fn value_helpers() {
        assert_eq!(value_to_string(&serde_json::json!("abc")).unwrap(), "abc");
        assert_eq!(value_to_string(&serde_json::json!(12)).unwrap(), "12");
        assert_eq!(value_to_i64(&serde_json::json!("42")), 42);
        assert_eq!(value_to_i64(&serde_json::json!(7)), 7);
        assert_eq!(value_to_i64(&serde_json::json!(null)), 0);
    }
}
