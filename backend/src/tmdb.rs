use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::ApiError;

pub const TMDB_BASE: &str = "https://api.themoviedb.org/3";
pub const TMDB_IMAGE_BASE: &str = "https://image.tmdb.org/t/p/w500";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TmdbItem {
    pub tmdb_id: i64,
    pub media_type: String,
    pub title: String,
    pub overview: String,
    pub poster_url: String,
    pub release_date: String,
    pub vote_average: f64,
}

#[derive(Debug, Deserialize)]
struct TmdbSearchResponse {
    #[serde(default)]
    results: Vec<TmdbRawItem>,
}

#[derive(Debug, Deserialize)]
struct TmdbRawItem {
    id: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    first_air_date: Option<String>,
    #[serde(default)]
    vote_average: f64,
}

pub fn validate_media_type(media_type: &str) -> Result<&'static str, ApiError> {
    match media_type {
        "movie" => Ok("movie"),
        "tv" => Ok("tv"),
        _ => Err(ApiError::bad_request(
            "media_type 仅支持 movie（电影）或 tv（剧集）",
        )),
    }
}

/// RFC 3986 风格的查询参数编码（仅保留非保留字符）。
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

pub fn poster_url(poster_path: &str) -> String {
    let path = poster_path.trim();
    if path.is_empty() {
        String::new()
    } else if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else {
        format!("{TMDB_IMAGE_BASE}{path}")
    }
}

pub fn build_search_url_lang(media_type: &str, query: &str, language: &str) -> String {
    format!(
        "{TMDB_BASE}/search/{media_type}?language={}&page=1&query={}",
        url_encode(language),
        url_encode(query)
    )
}

pub fn build_search_url(media_type: &str, query: &str) -> String {
    build_search_url_lang(media_type, query, "zh-CN")
}

/// 调用 TMDB v3 搜索接口。`api_key` 为 v3 API Key，或 v4 Read Access Token（JWT，以 eyJ 开头，走 Bearer 头）。
fn http_client() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| ApiError::internal(format!("初始化 HTTP 客户端失败：{e}")))
}

fn apply_auth(request: reqwest::RequestBuilder, api_key: &str) -> reqwest::RequestBuilder {
    if api_key.starts_with("eyJ") {
        request.bearer_auth(api_key)
    } else {
        request.query(&[("api_key", api_key)])
    }
}

fn normalize_lang(language: &str) -> &str {
    let l = language.trim();
    if l.is_empty() {
        "zh-CN"
    } else {
        l
    }
}

fn raw_to_item(raw: TmdbRawItem, media_type: &str) -> TmdbItem {
    TmdbItem {
        tmdb_id: raw.id,
        media_type: media_type.to_string(),
        title: raw
            .title
            .or(raw.name)
            .unwrap_or_else(|| format!("TMDB #{}", raw.id)),
        overview: raw.overview.unwrap_or_default(),
        poster_url: poster_url(raw.poster_path.as_deref().unwrap_or("")),
        release_date: raw
            .release_date
            .or(raw.first_air_date)
            .unwrap_or_default(),
        vote_average: raw.vote_average,
    }
}

/// 调用 TMDB v3 搜索接口（默认 zh-CN）。`api_key` 为 v3 API Key，或 v4 Read Access Token（JWT，以 eyJ 开头，走 Bearer 头）。
pub async fn search(
    api_key: &str,
    media_type: &str,
    query: &str,
) -> Result<Vec<TmdbItem>, ApiError> {
    search_with_lang(api_key, media_type, query, "zh-CN").await
}

/// 带语言参数的搜索（language 形如 zh-CN / zh-TW / en-US / ja-JP，空则 zh-CN）。
pub async fn search_with_lang(
    api_key: &str,
    media_type: &str,
    query: &str,
    language: &str,
) -> Result<Vec<TmdbItem>, ApiError> {
    let media_type = validate_media_type(media_type)?;
    let query = query.trim();
    if query.is_empty() {
        return Err(ApiError::bad_request("搜索关键词不能为空"));
    }
    if query.chars().count() > 80 {
        return Err(ApiError::bad_request("搜索关键词不能超过 80 个字符"));
    }
    let client = http_client()?;
    let url = build_search_url_lang(media_type, query, normalize_lang(language));
    let resp = apply_auth(client.get(&url).header("Accept", "application/json"), api_key)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 TMDB 失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "TMDB 返回错误状态：HTTP {}（请检查 TMDB_API_KEY 是否有效）",
            status.as_u16()
        )));
    }
    let body: TmdbSearchResponse = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 TMDB 响应失败：{e}")))?;
    Ok(body
        .results
        .into_iter()
        .take(12)
        .map(|raw| raw_to_item(raw, media_type))
        .collect())
}

/// 按 TMDB ID 直接取详情（刮削规则「指定 TMDB」使用）。
pub async fn detail(
    api_key: &str,
    media_type: &str,
    id: i64,
    language: &str,
) -> Result<TmdbItem, ApiError> {
    let media_type = validate_media_type(media_type)?;
    if id <= 0 {
        return Err(ApiError::bad_request("tmdb_id 必须为正整数"));
    }
    let client = http_client()?;
    let url = format!(
        "{TMDB_BASE}/{media_type}/{id}?language={}",
        url_encode(normalize_lang(language))
    );
    let resp = apply_auth(client.get(&url).header("Accept", "application/json"), api_key)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 TMDB 失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "TMDB 返回错误状态：HTTP {}（请检查 TMDB_API_KEY 或 tmdb_id 是否正确）",
            status.as_u16()
        )));
    }
    let raw: TmdbRawItem = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 TMDB 响应失败：{e}")))?;
    Ok(raw_to_item(raw, media_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_type_validation() {
        assert_eq!(validate_media_type("movie").unwrap(), "movie");
        assert_eq!(validate_media_type("tv").unwrap(), "tv");
        assert!(validate_media_type("person").is_err());
        assert!(validate_media_type("").is_err());
    }

    #[test]
    fn encoding_handles_unicode_and_symbols() {
        assert_eq!(url_encode("abc XYZ"), "abc%20XYZ");
        assert_eq!(url_encode("a&b=c"), "a%26b%3Dc");
        assert_eq!(url_encode("流浪地球"), "%E6%B5%81%E6%B5%AA%E5%9C%B0%E7%90%83");
        assert_eq!(url_encode("safe-_.~"), "safe-_.~");
    }

    #[test]
    fn poster_and_search_url() {
        assert_eq!(poster_url(""), "");
        assert_eq!(
            poster_url("/abc.jpg"),
            "https://image.tmdb.org/t/p/w500/abc.jpg"
        );
        assert_eq!(poster_url("https://x/y.jpg"), "https://x/y.jpg");
        let url = build_search_url("movie", "星际穿越");
        assert!(url.starts_with("https://api.themoviedb.org/3/search/movie?"));
        assert!(url.contains("language=zh-CN"));
        assert!(url.contains("query=%E6%98%9F%E9%99%85%E7%A9%BF%E8%B6%8A"));
        let en = build_search_url_lang("tv", "三体", "en-US");
        assert!(en.starts_with("https://api.themoviedb.org/3/search/tv?"));
        assert!(en.contains("language=en-US"));
        assert_eq!(build_search_url_lang("movie", "x", "zh-CN"), build_search_url("movie", "x"));
    }
}
