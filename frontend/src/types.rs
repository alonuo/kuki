use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Me {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub permissions: Vec<String>,
    #[serde(default)]
    pub is_admin: bool,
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

/// 管理员专属面板设置（密钥只返回是否已配置）
#[derive(Clone, Debug, Deserialize, Serialize, Default)]
pub struct SystemSettingsDto {
    pub app_base_url: String,
    pub pay_notify_base_url: String,
    pub cookie_secure: bool,
    pub expose_reset_token: bool,
    pub trust_proxy_headers: bool,
    pub login_rate_limit_max: i64,
    pub login_rate_limit_window_secs: i64,
    pub tmdb_api_key_set: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: String,
    pub smtp_username: String,
    pub smtp_from: String,
    pub smtp_password_set: bool,
    pub alipay_app_id: String,
    pub alipay_public_key: String,
    pub alipay_gateway: String,
    pub alipay_private_key_set: bool,
    pub epay_gateway: String,
    pub epay_pid: String,
    pub epay_key_set: bool,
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

// ============================ 支付 / 会员 ============================

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct VipPackageDto {
    pub id: i64,
    pub name: String,
    pub days: i32,
    pub price_cents: i64,
    pub description: String,
    pub enabled: bool,
    pub sort: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TopupPackageDto {
    pub id: i64,
    pub label: String,
    pub amount_cents: i64,
    pub bonus_cents: i64,
    pub enabled: bool,
    pub sort: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PayChannels {
    pub alipay_f2f: bool,
    pub epay: bool,
    pub balance: bool,
    pub mock: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PayCatalog {
    pub vip_packages: Vec<VipPackageDto>,
    pub topup_packages: Vec<TopupPackageDto>,
    pub balance_cents: i64,
    pub vip_expires_at: Option<String>,
    pub channels: PayChannels,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PayOrderDto {
    pub id: i64,
    pub order_no: String,
    pub user_id: i64,
    pub username: String,
    pub kind: String,
    pub package_id: Option<i64>,
    pub package_name: String,
    pub amount_cents: i64,
    pub bonus_cents: i64,
    pub credit_days: i32,
    pub channel: String,
    pub status: String,
    pub pay_url: String,
    pub trade_no: String,
    pub expires_at: String,
    pub paid_at: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CreateOrderResp {
    pub order: PayOrderDto,
    pub pay_type: String,
    pub qr_svg: Option<String>,
    pub pay_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AdminOrdersResp {
    pub items: Vec<PayOrderDto>,
    pub total: i64,
    pub page: i64,
    pub limit: i64,
}

// ============================ 数据库管理 ============================

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbOverviewDto {
    pub server_version: String,
    pub database: String,
    pub database_bytes: i64,
    pub database_size: String,
    pub started_at: Option<String>,
    pub max_connections: i32,
    pub active_connections: i64,
    pub table_count: i64,
    pub own_pid: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbTableDto {
    pub schema: String,
    pub name: String,
    pub row_estimate: i64,
    pub total_bytes: i64,
    pub total_size: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbColumnDto {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub max_length: Option<i32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbIndexDto {
    pub name: String,
    pub definition: String,
    pub is_primary: bool,
    pub is_unique: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbStructureDto {
    pub schema: String,
    pub table: String,
    pub columns: Vec<DbColumnDto>,
    pub primary_key: Vec<String>,
    pub indexes: Vec<DbIndexDto>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbRowsPageDto {
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub rows: Vec<serde_json::Value>,
    pub total: i64,
    pub page: i64,
    pub limit: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbSessionDto {
    pub pid: i32,
    pub usename: Option<String>,
    pub application_name: Option<String>,
    pub client: Option<String>,
    pub state: Option<String>,
    pub query: String,
    pub backend_start: Option<String>,
    pub state_change: Option<String>,
    pub is_self: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbQueryOutcomeDto {
    pub kind: String,
    pub columns: Vec<String>,
    pub rows: Vec<serde_json::Value>,
    pub row_count: usize,
    pub affected_rows: i64,
    pub truncated: bool,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbActionResult {
    pub ok: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbRestoreOutcomeDto {
    pub ok: bool,
    pub format: String,
    pub tables: usize,
    pub rows: usize,
    pub message: String,
    #[serde(default)]
    pub pre_restore_backup: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbSavedConnDto {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub has_password: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbConnectionDto {
    pub source: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub config_file: String,
    pub ignore_saved: bool,
    pub saved: Option<DbSavedConnDto>,
    pub can_auto_create_database: bool,
    pub note: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbConnTestDto {
    pub ok: bool,
    pub database_exists: bool,
    pub can_create_database: bool,
    pub server_version: String,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DbSimpleResult {
    pub ok: bool,
    #[serde(default)]
    pub removed: bool,
    #[serde(default)]
    pub message: String,
}

// ============================ 播放器对接 ============================

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PlayerDto {
    pub provider: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub base_url: String,
    #[serde(default)]
    pub has_api_key: bool,
    pub deep_link_template: String,
    pub sort: i32,
    pub updated_at: String,
    #[serde(default)]
    pub is_emby: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PlayerLinkDto {
    pub provider: String,
    pub name: String,
    pub deep_link: Option<String>,
    #[serde(default)]
    pub base_url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PlayLinkDto {
    pub ok: bool,
    pub media_id: i64,
    pub title: String,
    pub url: String,
    pub token: String,
    pub expires_in: i64,
    pub expires_at: String,
    pub players: Vec<PlayerLinkDto>,
}

// ============================ STRM 播放与播放记录 ============================

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PlayRecordDto {
    pub id: i64,
    pub user_id: i64,
    pub username: String,
    pub media_id: Option<i64>,
    pub strm_file_id: Option<i64>,
    pub title: String,
    pub provider: String,
    pub client: String,
    pub status: String,
    pub detail: String,
    pub ip: String,
    pub user_agent: String,
    pub played_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StrmPlayItemDto {
    pub strm_file_id: i64,
    pub job_id: i64,
    pub job_name: String,
    pub provider: String,
    pub title: String,
    pub remote_name: String,
    pub local_rel_path: String,
    pub media_id: Option<i64>,
    pub media_title: Option<String>,
    pub playback_url: String,
    pub matched: bool,
    /// 是否已缓存自动生成的分享链接
    pub share_ready: bool,
    /// 分享状态：none / pending / ready / failed
    pub share_state: String,
    /// 分享创建失败原因（空串表示无错误）
    pub share_error: String,
    /// 当前用户在该 STRM 上的网盘副本状态（received / watched / cleaned；未转存为 null）
    pub receipt_status: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StrmPlayListDto {
    pub ok: bool,
    pub play_key: String,
    pub base_url: String,
    pub items: Vec<StrmPlayItemDto>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PlayRecordsDto {
    pub ok: bool,
    pub scope: String,
    pub total: i64,
    pub items: Vec<PlayRecordDto>,
}

// ============================ 云端整理 / 归档 ============================

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ArchiveJobDto {
    pub id: i64,
    pub name: String,
    pub mount_id: i64,
    pub source_dir: String,
    pub dest_dir: String,
    pub strm_job_id: Option<i64>,
    pub enabled: bool,
    pub last_run_at: Option<String>,
    pub last_status: String,
    pub last_message: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ArchivePlanItemDto {
    pub source_id: String,
    pub source_name: String,
    pub target_name: String,
    pub target_dir: String,
    pub title: String,
    pub year: String,
    pub tmdb_id: Option<i64>,
    pub status: String,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ArchiveRunDto {
    pub ok: bool,
    pub dry_run: bool,
    pub total: usize,
    pub moved: usize,
    pub failed: usize,
    pub skipped: usize,
    pub items: Vec<ArchivePlanItemDto>,
    pub strm_message: String,
    pub message: String,
}
