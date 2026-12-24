use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;

use crate::{auth, error::ApiError, tmdb, tmdb::TmdbItem, AppState};

fn default_media_type() -> String {
    "movie".to_string()
}

#[derive(Deserialize)]
pub struct TmdbSearchQuery {
    query: String,
    #[serde(default = "default_media_type")]
    media_type: String,
}

/// TMDB 刮削：管理员（media:manage）按关键词搜索电影/剧集，返回标题、简介、海报等用于填充资源表单。
pub async fn search_tmdb(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TmdbSearchQuery>,
) -> Result<Json<Vec<TmdbItem>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("media:manage")?;

    let key = state.cfg().tmdb_api_key;
    let Some(api_key) = key.as_deref() else {
        return Err(ApiError::ServiceUnavailable(
            "未配置 TMDB_API_KEY，无法使用 TMDB 刮削功能；请在管理员面板「系统设置」中填写 TMDB API Key 后重试".into(),
        ));
    };

    let items = tmdb::search(api_key, &query.media_type, &query.query).await?;
    Ok(Json(items))
}
