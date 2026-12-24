
use serde::{Deserialize, Serialize};

use crate::{cloud, cloud_transfer, error::ApiError, tmdb::url_encode};

/// 网盘挂载浏览到的条目（目录或文件）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudEntry {
    pub id: String,
    pub name: String,
    pub is_dir: bool,
    pub size: i64,
    pub modified: String,
    /// 115：文件 pickcode（用于取播放直链；目录或 123 为空）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pickcode: String,
    /// 123：文件 Etag（download_info 取直链需要）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub etag: String,
    /// 123：文件 S3KeyFlag
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub s3key_flag: String,
}

fn http_client() -> Result<reqwest::Client, ApiError> {
    crate::http::client(15)
        .map(|c| c.clone())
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
        pickcode: if is_dir {
            String::new()
        } else {
            format!("pc_{id}")
        },
        etag: if is_dir {
            String::new()
        } else {
            format!("etag_{id}")
        },
        s3key_flag: if is_dir {
            String::new()
        } else {
            "mock-s3key".to_string()
        },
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

/// 单次目录列表最多翻页数（每页 100 条，最多 10000 条），防止异常接口导致无限翻页。
const MAX_LIST_PAGES: usize = 100;

/// 列出某个挂载网盘目录下的内容（兼容旧调用方，忽略完整性标记）。
pub async fn list_dir(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    dir: &str,
) -> Result<Vec<CloudEntry>, ApiError> {
    Ok(list_dir_checked(mock_driver, provider, cookie, dir).await?.0)
}

/// 列出某个挂载网盘目录下的全部内容，返回 `(条目, 是否完整)`。
/// `complete=false` 表示达到翻页上限或接口分页信息异常，调用方不得据此判断远端文件已删除。
///
/// - `mock_driver=true`：返回固定演示目录树（开发/测试用，生产环境会被配置校验禁止）。
/// - 否则调用 115 / 123 网页端接口（使用管理员本人已绑定的 Cookie）。
pub async fn list_dir_checked(
    mock_driver: bool,
    provider: &str,
    cookie: &str,
    dir: &str,
) -> Result<(Vec<CloudEntry>, bool), ApiError> {
    let provider = cloud::validate_provider(provider)?;
    if mock_driver {
        return Ok((mock_list(dir), true));
    }
    match provider {
        "115" => list_115(cookie, dir).await,
        "123" => list_123(cookie, dir).await,
        _ => Err(ApiError::bad_request("不支持的网盘类型")),
    }
}

/// 115 网盘网页端文件列表接口（webapi.115.com），按 offset 翻页。
async fn list_115(cookie: &str, dir: &str) -> Result<(Vec<CloudEntry>, bool), ApiError> {
    let cid = if dir.trim().is_empty() { "0" } else { dir.trim() };
    let client = http_client()?;
    let mut entries: Vec<CloudEntry> = Vec::new();
    for page in 0..MAX_LIST_PAGES {
        let offset = page * 100;
        let url = format!(
            "https://webapi.115.com/files?aid=1&cid={}&o=user_ptime&asc=0&show_dir=1&limit=100&offset={offset}&snap=0&natsort=0&record_open_time=1&format=json&fc_mix=0",
            url_encode(cid)
        );
        let resp = client
            .get(&url)
            .header("Cookie", cookie)
            .header("User-Agent", "Mozilla/5.0 115Browser/27.0.5.7")
            .header("Accept", "application/json;charset=UTF-8")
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
        let page_len = items.len();
        entries.extend(items.into_iter().map(|item| {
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
                pickcode: if is_file {
                    item.get("pc").and_then(value_to_string).unwrap_or_default()
                } else {
                    String::new()
                },
                etag: String::new(),
                s3key_flag: String::new(),
            }
        }));
        if page_len < 100 {
            return Ok((entries, true));
        }
    }
    // 达到翻页上限仍未结束：返回已取部分但标记不完整
    Ok((entries, false))
}

/// 123 云盘网页端文件列表接口（yun.123pan.com/b/api/file/list/new），按 Next/Page 翻页，需要签名 + Bearer sso-token。
async fn list_123(cookie: &str, dir: &str) -> Result<(Vec<CloudEntry>, bool), ApiError> {
    let parent_id: i64 = if dir.trim().is_empty() {
        0
    } else {
        dir.trim().parse::<i64>().map_err(|_| {
            ApiError::bad_request("123 云盘的目录 ID 必须为数字（根目录为 0）")
        })?
    };
    let token = cloud_transfer::token_123(cookie)?;
    let client = http_client()?;
    let mut entries: Vec<CloudEntry> = Vec::new();
    let mut next = "0".to_string();
    for page in 1..=MAX_LIST_PAGES {
        let url = format!(
            "https://yun.123pan.com/b/api/file/list/new?driveId=0&limit=100&next={}&orderBy=file_id&orderDirection=desc&parentFileId={parent_id}&trashed=false&SearchData=&Page={page}&OnlyLookAbnormalFile=0&event=homeListFile&operateType=4&inDirectSpace=false",
            url_encode(&next)
        );
        let signed = cloud_transfer::signed_url_123(&url);
        let resp = client
            .get(&signed)
            .header("authorization", format!("Bearer {token}"))
            .header("origin", "https://yun.123pan.com")
            .header("referer", "https://yun.123pan.com/")
            .header("platform", "web")
            .header("app-version", "3")
            .header("accept", "application/json,text/plain,*/*")
            .header(
                "user-agent",
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36",
            )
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

        let code = body
            .get("code")
            .or_else(|| body.get("Code"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if code != 0 && code != 200 {
            let msg = body
                .get("message")
                .or_else(|| body.get("Message"))
                .and_then(value_to_string)
                .unwrap_or_else(|| format!("错误码 {code}"));
            return Err(ApiError::BadGateway(format!(
                "123 云盘返回错误：{msg}（Cookie 可能已失效，请重新绑定）"
            )));
        }

        let items = body
            .pointer("/data/InfoList")
            .or_else(|| body.pointer("/Data/InfoList"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let page_len = items.len();
        entries.extend(items.into_iter().map(|item| {
            let type_val = item.get("Type").map(value_to_i64).unwrap_or(0);
            // 123 云盘网页接口约定：Type=1 为目录，Type=0 为文件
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
                pickcode: String::new(),
                etag: if is_dir {
                    String::new()
                } else {
                    item.get("Etag").and_then(value_to_string).unwrap_or_default()
                },
                s3key_flag: if is_dir {
                    String::new()
                } else {
                    item.get("S3KeyFlag")
                        .and_then(value_to_string)
                        .unwrap_or_default()
                },
            }
        }));

        let next_val = body
            .pointer("/data/Next")
            .or_else(|| body.pointer("/Data/Next"))
            .and_then(value_to_string)
            .unwrap_or_default();
        let next_trimmed = next_val.trim();
        if next_trimmed.is_empty() || next_trimmed == "0" {
            // 满页却无明确结束标记：无法确认是否还有下一页，按不完整处理（避免误删）
            if page_len >= 100 && next_trimmed.is_empty() {
                return Err(ApiError::BadGateway(
                    "123 云盘分页标记缺失，无法确认目录是否完整".to_string(),
                ));
            }
            return Ok((entries, true));
        }
        next = next_trimmed.to_string();
    }
    Ok((entries, false))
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
        assert!(root[0].pickcode.is_empty());

        let movies = list_dir(true, "115", "", "d_movies").await.unwrap();
        assert_eq!(movies.len(), 2);
        assert!(!movies[0].is_dir);
        assert!(movies[0].size > 0);
        assert_eq!(movies[0].pickcode, "pc_f_movie_1");
        assert_eq!(movies[0].etag, "etag_f_movie_1");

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
