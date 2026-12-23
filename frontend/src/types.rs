use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Me {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RoleBrief {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UserDto {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub status: String,
    pub roles: Vec<RoleBrief>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RoleDto {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub is_system: bool,
    pub permissions: Vec<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PermissionDto {
    pub id: i64,
    pub code: String,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AuditItem {
    pub id: i64,
    pub actor_id: Option<i64>,
    pub actor_name: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub detail: String,
    pub ip: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AuditPage {
    pub items: Vec<AuditItem>,
    pub total: i64,
    pub page: i64,
    pub limit: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ForgotResp {
    pub ok: bool,
    pub message: String,
    pub reset_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CloudAccountDto {
    pub provider: String,
    pub masked_cookie: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MediaDto {
    pub id: i64,
    pub title: String,
    pub category: String,
    pub provider: String,
    pub description: String,
    pub poster_url: String,
    pub created_at: String,
    pub updated_at: String,
    pub can_fetch: bool,
    /// 当前用户对该资源的接收状态：received / watched / cleaned；未接收为 null
    #[serde(default)]
    pub receipt_status: Option<String>,
    /// 已转存到本人网盘时的远端文件名（存在时才显示“播放”按钮）
    #[serde(default)]
    pub remote_name: Option<String>,
    #[serde(default)]
    pub share_url: Option<String>,
    #[serde(default)]
    pub access_code: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FetchResp {
    pub id: i64,
    pub title: String,
    pub provider: String,
    pub share_url: String,
    pub access_code: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TmdbItem {
    pub tmdb_id: i64,
    pub media_type: String,
    pub title: String,
    pub overview: String,
    pub poster_url: String,
    pub release_date: String,
    pub vote_average: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CloudMountDto {
    pub id: i64,
    pub name: String,
    pub provider: String,
    pub remote_root: String,
    pub mount_path: String,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CloudEntry {
    pub id: String,
    pub name: String,
    pub is_dir: bool,
    pub size: i64,
    pub modified: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CloudLsResp {
    pub mount_id: i64,
    #[serde(default)]
    pub mount_name: String,
    pub provider: String,
    pub dir: String,
    pub entries: Vec<CloudEntry>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PlayResp {
    pub url: String,
    pub provider: String,
    #[serde(default)]
    pub expires_hint: String,
    #[serde(default)]
    pub mock: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StrmJobDto {
    pub id: i64,
    pub name: String,
    pub mount_id: i64,
    pub mount_name: String,
    pub provider: String,
    pub local_dir: String,
    pub scrape_tmdb: bool,
    pub schedule_mode: String,
    pub schedule_hour: i32,
    pub schedule_minute: i32,
    pub schedule_weekday: i32,
    pub schedule_day: i32,
    pub realtime: bool,
    pub realtime_interval_secs: i32,
    pub enabled: bool,
    pub last_run_at: Option<String>,
    pub last_status: String,
    pub last_message: String,
    pub strm_count: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StrmRunResp {
    pub ok: bool,
    pub scanned: i64,
    pub generated: i64,
    pub removed: i64,
    pub failed: i64,
    pub scraped: i64,
    #[serde(default)]
    pub skipped: i64,
    #[serde(default)]
    pub unchanged: i64,
    pub message: String,
}

/// 全局刮削设置（命名模板 / 刮削开关 / 语言）
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ScrapeSettingsDto {
    pub movie_dir_tpl: String,
    pub movie_file_tpl: String,
    pub tv_dir_tpl: String,
    pub season_dir_tpl: String,
    pub tv_file_tpl: String,
    pub unmatched_dir: String,
    pub write_nfo: bool,
    pub download_poster: bool,
    pub language: String,
}

/// 刮削规则
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ScrapeRuleDto {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub priority: i32,
    pub job_id: Option<i64>,
    pub job_name: Option<String>,
    pub match_mode: String,
    pub pattern: String,
    pub action: String,
    pub tmdb_id: Option<i64>,
    pub tmdb_media_type: String,
    pub rename_title: String,
    pub rename_year: String,
    pub rename_season: Option<i32>,
    pub rename_episode: Option<i32>,
    pub note: String,
}
