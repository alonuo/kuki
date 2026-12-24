use std::env;
use serde::{Deserialize, Serialize};

use crate::{cloud, mail};

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    /// 数据库连接来源：saved（面板保存的自定义配置）/ env（DATABASE_URL）/ pg_env（PG* 环境变量）/ default（默认本机 PostgreSQL）
    pub db_source: String,
    /// 面板保存的自定义 PostgreSQL 连接配置文件路径（默认 DATA_DIR/db_connection.json）
    pub db_config_file: String,
    /// 是否忽略面板保存的自定义连接配置（IGNORE_SAVED_DB=1）
    pub db_ignore_saved: bool,
    pub port: u16,
    pub app_env: String,
    pub cookie_secure: bool,
    pub expose_reset_token: bool,
    pub frontend_dist: String,
    pub admin_username: Option<String>,
    pub admin_email: String,
    pub admin_password: Option<String>,
    /// 用于加密网盘 CK 的密钥材料（经 SHA-256 派生为 AES-256 密钥）
    pub ck_secret: String,
    /// TMDB API Key（v3 key 或 v4 Read Access Token）；未配置时刮削接口返回 503
    pub tmdb_api_key: Option<String>,
    /// 开发/测试用：网盘挂载浏览使用内置演示目录树（生产环境禁止启用）
    pub cloud_driver_mock: bool,
    /// 开发/测试用：Emby 对接返回内置演示响应（不访问真实 Emby 服务器；生产环境禁止启用）
    pub emby_mock: bool,
    /// 登录限流：窗口内允许的失败登录次数上限与窗口秒数
    pub login_rate_limit_max: i64,
    pub login_rate_limit_window_secs: i64,
    /// 是否信任 X-Forwarded-For（默认生产 false、开发 true）；未启用时按 TCP 对端地址识别客户端
    pub trust_proxy_headers: bool,
    /// SMTP 配置；未配置时忘记密码走开发回退（令牌写日志 / 按 EXPOSE_RESET_TOKEN 返回）
    pub smtp: Option<mail::SmtpConfig>,
    /// 用于邮件正文中的面板地址
    pub app_base_url: String,
    /// 本地 STRM 媒体库根目录（所有同步任务的 local_dir 都相对它）
    pub strm_root_dir: String,
    pub alipay_app_id: String,
    pub alipay_private_key: String,
    pub alipay_public_key: String,
    pub alipay_gateway: String,
    pub epay_gateway: String,
    pub epay_pid: String,
    pub epay_key: String,
    pub pay_mock: bool,
    pub pay_notify_base_url: String,
}

fn env_bool(name: &str) -> Option<bool> {
    env::var(name)
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

fn env_non_empty(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 仅保留 URL 非保留字符，其余（如 `@ : / ? # %`）做百分号编码。
fn percent_encode(input: &str) -> String {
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

/// 解析数据库连接串：
/// 1. 显式 `DATABASE_URL` 优先；
/// 2. 未设置时按 libpq 约定的 `PG*` 环境变量自动对接本机 PostgreSQL：
///    `PGHOST` 默认 `127.0.0.1`、`PGPORT` 默认 `5432`、`PGUSER` 默认 `postgres`、
///    `PGPASSWORD` 默认空、`PGDATABASE` 默认 `kuki`。
pub fn resolve_database_url(
    explicit: Option<String>,
    pg_host: Option<String>,
    pg_port: Option<String>,
    pg_user: Option<String>,
    pg_password: Option<String>,
    pg_database: Option<String>,
) -> Result<String, String> {
    if let Some(url) = explicit {
        return Ok(url);
    }
    let host = pg_host.unwrap_or_else(|| "127.0.0.1".to_string());
    let port_raw = pg_port.unwrap_or_else(|| "5432".to_string());
    let port: u16 = port_raw
        .parse()
        .map_err(|_| format!("PGPORT 不是合法端口：{port_raw}"))?;
    let user = pg_user.unwrap_or_else(|| "postgres".to_string());
    let database = pg_database.unwrap_or_else(|| "kuki".to_string());
    let password = pg_password.unwrap_or_default();
    let user_enc = percent_encode(&user);
    let auth = if password.is_empty() {
        user_enc
    } else {
        format!("{user_enc}:{}", percent_encode(&password))
    };
    let host_part = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    Ok(format!(
        "postgres://{auth}@{host_part}:{port}/{}",
        percent_encode(&database)
    ))
}

/// 用于日志输出：隐藏连接串里的密码。
pub fn mask_database_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let Some(at) = rest.rfind('@') else {
        return url.to_string();
    };
    let (userinfo, hostpart) = rest.split_at(at);
    let masked_user = match userinfo.split_once(':') {
        Some((user, _)) => format!("{user}:***"),
        None => userinfo.to_string(),
    };
    format!("{scheme}://{masked_user}{hostpart}")
}

/// 面板保存的自定义 PostgreSQL 连接配置（写入 `{DATA_DIR}/db_connection.json`，权限 0600）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedDbConfig {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    #[serde(default)]
    pub password: String,
}

impl SavedDbConfig {
    /// 是否设置了密码（接口只返回该布尔值，不回显密码）。
    pub fn has_password(&self) -> bool {
        !self.password.is_empty()
    }
}

pub fn saved_db_config_path(data_dir: &str) -> String {
    format!("{}/db_connection.json", data_dir.trim_end_matches('/'))
}

/// 校验自定义连接参数（只做格式校验，不访问网络）。
pub fn validate_saved_db_config(cfg: &SavedDbConfig) -> Result<(), String> {
    let host = cfg.host.trim();
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("主机地址不能为空且不能包含空白或控制字符".to_string());
    }
    if cfg.port == 0 {
        return Err("端口必须在 1-65535 之间".to_string());
    }
    let user = cfg.user.trim();
    if user.is_empty() || user.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("用户名不能为空且不能包含空白或控制字符".to_string());
    }
    let db = cfg.database.trim();
    if db.is_empty() || db.len() > 63 || db.chars().any(|c| c.is_control()) {
        return Err("数据库名不能为空、最长 63 个字符且不能包含控制字符".to_string());
    }
    Ok(())
}

/// 只有「非保留、合法标识符」的库名才允许自动创建（绝不尝试创建 postgres / template* 等系统库）。
pub fn can_auto_create_database(name: &str) -> bool {
    let n = name.trim();
    if n.is_empty() || n.len() > 63 {
        return false;
    }
    if n.eq_ignore_ascii_case("postgres")
        || n.eq_ignore_ascii_case("template0")
        || n.eq_ignore_ascii_case("template1")
    {
        return false;
    }
    n.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 按字段拼装 PostgreSQL 连接串（对用户名/密码/库名做百分号编码，IPv6 主机自动加方括号）。
pub fn build_database_url(
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    database: &str,
) -> String {
    let user_enc = percent_encode(user);
    let auth = if password.is_empty() {
        user_enc
    } else {
        format!("{user_enc}:{}", percent_encode(password))
    };
    let host_part = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    format!(
        "postgres://{auth}@{host_part}:{port}/{}",
        percent_encode(database)
    )
}

/// 读取面板保存的自定义连接配置；不存在、解析失败或字段非法时返回 None。
pub fn load_saved_db_config(path: &str) -> Option<SavedDbConfig> {
    let text = std::fs::read_to_string(path).ok()?;
    let cfg: SavedDbConfig = serde_json::from_str(&text).ok()?;
    if validate_saved_db_config(&cfg).is_err() {
        return None;
    }
    Some(cfg)
}

/// 保存自定义连接配置（自动创建目录，Unix 下权限 0600）。
pub fn save_db_config(path: &str, cfg: &SavedDbConfig) -> Result<(), String> {
    validate_saved_db_config(cfg)?;
    let p = std::path::Path::new(path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
        }
    }
    let body = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化配置失败：{e}"))?;
    std::fs::write(p, format!("{body}\n")).map_err(|e| format!("写入配置失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// 删除面板保存的自定义连接配置；返回是否确实删除了文件。
pub fn clear_saved_db_config(path: &str) -> Result<bool, String> {
    let p = std::path::Path::new(path);
    if !p.exists() {
        return Ok(false);
    }
    std::fs::remove_file(p).map_err(|e| format!("删除配置失败：{e}"))?;
    Ok(true)
}

/// 决定最终数据库连接串与来源：
/// 面板保存的配置（可用 IGNORE_SAVED_DB=1 忽略）> DATABASE_URL > PG* 环境变量 > 默认本机 PostgreSQL。
#[allow(clippy::too_many_arguments)]
pub fn resolve_database_source(
    saved_path: String,
    ignore_saved: bool,
    explicit: Option<String>,
    pg_host: Option<String>,
    pg_port: Option<String>,
    pg_user: Option<String>,
    pg_password: Option<String>,
    pg_database: Option<String>,
) -> Result<(String, String), String> {
    if !ignore_saved {
        if let Some(saved) = load_saved_db_config(&saved_path) {
            return Ok((
                build_database_url(
                    &saved.host,
                    saved.port,
                    &saved.user,
                    &saved.password,
                    &saved.database,
                ),
                "saved".to_string(),
            ));
        }
    }
    if let Some(url) = explicit {
        return Ok((url, "env".to_string()));
    }
    let any_pg = pg_host.is_some()
        || pg_port.is_some()
        || pg_user.is_some()
        || pg_password.is_some()
        || pg_database.is_some();
    let url = resolve_database_url(None, pg_host, pg_port, pg_user, pg_password, pg_database)?;
    Ok((
        url,
        if any_pg {
            "pg_env".to_string()
        } else {
            "default".to_string()
        },
    ))
}
impl Config {
    pub fn from_env() -> Result<Self, String> {
        let data_dir = env::var("DATA_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "./data".to_string());
        let db_config_file = saved_db_config_path(&data_dir);
        let db_ignore_saved = env_bool("IGNORE_SAVED_DB").unwrap_or(false);
        let (database_url, db_source) = resolve_database_source(
            db_config_file.clone(),
            db_ignore_saved,
            env_non_empty("DATABASE_URL"),
            env_non_empty("PGHOST"),
            env_non_empty("PGPORT"),
            env_non_empty("PGUSER"),
            env_non_empty("PGPASSWORD"),
            env_non_empty("PGDATABASE"),
        )?;
        let app_env = env::var("APP_ENV")
            .unwrap_or_else(|_| "development".into())
            .trim()
            .to_ascii_lowercase();
        let port = env::var("PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(3000);
        // 仅显式 development / dev / test 视为开发测试；其余（含 prod / production / 拼写变体 / 未识别值）一律按生产处理
        let is_prod = !matches!(app_env.as_str(), "development" | "dev" | "test");
        let cookie_secure = env_bool("COOKIE_SECURE").unwrap_or(is_prod);

        let frontend_dist = env::var("FRONTEND_DIST").unwrap_or_else(|_| "frontend/dist".into());
        let admin_username = env::var("ADMIN_USERNAME")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let admin_email = env::var("ADMIN_EMAIL")
            .ok()
            .map(|v| v.trim().to_lowercase())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "admin@example.com".into());
        let admin_password = env::var("ADMIN_PASSWORD").ok().filter(|v| !v.is_empty());

        let tmdb_api_key = env::var("TMDB_API_KEY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let cloud_driver_mock = env_bool("CLOUD_DRIVER_MOCK").unwrap_or(false);
        if cloud_driver_mock && is_prod {
            return Err(
                "生产环境禁止启用 CLOUD_DRIVER_MOCK（仅用于开发/测试的演示网盘驱动）".to_string(),
            );
        }

        let emby_mock = env_bool("EMBY_MOCK").unwrap_or(false);
        if emby_mock && is_prod {
            return Err("生产环境禁止启用 EMBY_MOCK（仅用于开发/测试的 Emby 演示响应）".to_string());
        }

        let ck_secret = match env::var("CK_ENCRYPTION_KEY") {
            Ok(value) if !value.trim().is_empty() => value,
            _ => {
                let file_path = env::var("CK_ENCRYPTION_KEY_FILE")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| format!("{}/ck_encryption_key", data_dir.trim_end_matches('/')));
                match load_or_create_secret_file(std::path::Path::new(&file_path)) {
                    Ok(secret) => {
                        tracing::info!("未设置 CK_ENCRYPTION_KEY，使用密钥文件 {file_path}（不存在时自动生成，重启保持不变，请妥善备份）");
                        secret
                    }
                    Err(e) if is_prod => {
                        return Err(format!(
                            "未设置 CK_ENCRYPTION_KEY 且无法读取/生成密钥文件（{file_path}）：{e}；请设置 CK_ENCRYPTION_KEY，或确保 DATA_DIR 可写"
                        ));
                    }
                    Err(e) => {
                        tracing::warn!("无法读写密钥文件（{file_path}）：{e}；开发模式改用内置回退密钥");
                        cloud::DEV_FALLBACK_SECRET.to_string()
                    }
                }
            }
        };

        // SMTP：同时提供 HOST / USERNAME / PASSWORD 时启用真实邮件发送
        let smtp_host = env::var("SMTP_HOST")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let smtp_username = env::var("SMTP_USERNAME")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let smtp_password = env::var("SMTP_PASSWORD").ok().filter(|v| !v.is_empty());
        let smtp_port: u16 = env::var("SMTP_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(465);
        let smtp_tls_raw = env::var("SMTP_TLS")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let smtp_tls = match smtp_tls_raw.as_str() {
            "tls" | "ssl" => "tls".to_string(),
            "starttls" => "starttls".to_string(),
            "none" | "plain" => "none".to_string(),
            _ => {
                if smtp_port == 465 {
                    "tls".to_string()
                } else if smtp_port == 25 {
                    "starttls".to_string()
                } else {
                    "starttls".to_string()
                }
            }
        };
        let smtp = match (smtp_host, smtp_username, smtp_password) {
            (Some(host), Some(username), Some(password)) => {
                let from = env::var("SMTP_FROM")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| username.clone());
                Some(mail::SmtpConfig {
                    host,
                    port: smtp_port,
                    username,
                    password,
                    from,
                    tls: smtp_tls,
                })
            }
            _ => None,
        };

        // 默认绝不自动回显重置令牌；开发调试需显式设置 EXPOSE_RESET_TOKEN=true
        let expose_reset_token = env_bool("EXPOSE_RESET_TOKEN").unwrap_or(false);

        let app_base_url = env::var("APP_BASE_URL")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "http://localhost:3000".to_string());

        let strm_root_dir = env::var("STRM_ROOT_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "./strm_library".to_string());

        let login_rate_limit_max = env::var("LOGIN_RATE_LIMIT_MAX")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .map(|v| v.clamp(1, 100))
            .unwrap_or(5);
        let login_rate_limit_window_secs = env::var("LOGIN_RATE_LIMIT_WINDOW_SECS")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .map(|v| v.clamp(10, 86_400))
            .unwrap_or(600);
        let trust_proxy_headers = env_bool("TRUST_PROXY_HEADERS").unwrap_or(!is_prod);
        if trust_proxy_headers && is_prod {
            tracing::warn!(
                "TRUST_PROXY_HEADERS=true：生产环境仅在面板前面有可信反向代理（且代理会覆盖 X-Forwarded-For）时才可启用"
            );
        }
        // 支付渠道配置：支付宝当面付（公钥模式 RSA2）与易支付兼容网关；演示渠道仅非生产可用
        let alipay_app_id = env::var("ALIPAY_APP_ID")
            .map(|v| v.trim().to_string())
            .unwrap_or_default();
        let alipay_private_key = env::var("ALIPAY_APP_PRIVATE_KEY")
            .map(|v| normalize_pem_env(&v, true))
            .unwrap_or_default();
        let alipay_public_key = env::var("ALIPAY_PUBLIC_KEY")
            .map(|v| normalize_pem_env(&v, false))
            .unwrap_or_default();
        let alipay_gateway = env::var("ALIPAY_GATEWAY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "https://openapi.alipay.com/gateway.do".to_string());
        let epay_gateway = env::var("EPAY_GATEWAY")
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .unwrap_or_default();
        let epay_pid = env::var("EPAY_PID")
            .map(|v| v.trim().to_string())
            .unwrap_or_default();
        let epay_key = env::var("EPAY_KEY")
            .map(|v| v.trim().to_string())
            .unwrap_or_default();
        let pay_mock = env_bool("PAY_MOCK").unwrap_or(false);
        if pay_mock && is_prod {
            return Err("生产环境禁止启用 PAY_MOCK（仅用于开发/测试的演示支付渠道）".to_string());
        }
        let pay_notify_base_url = env::var("PAY_NOTIFY_BASE_URL")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| app_base_url.clone());

        Ok(Self {
            database_url,
            db_source,
            db_config_file,
            db_ignore_saved,
            port,
            app_env,
            cookie_secure,
            expose_reset_token,
            frontend_dist,
            admin_username,
            admin_email,
            admin_password,
            ck_secret,
            tmdb_api_key,
            cloud_driver_mock,
            emby_mock,
            login_rate_limit_max,
            login_rate_limit_window_secs,
            trust_proxy_headers,
            smtp,
            app_base_url,
            strm_root_dir,
            alipay_app_id,
            alipay_private_key,
            alipay_public_key,
            alipay_gateway,
            epay_gateway,
            epay_pid,
            epay_key,
            pay_mock,
            pay_notify_base_url,
        })
    }

    pub fn alipay_configured(&self) -> bool {
        !self.alipay_app_id.trim().is_empty()
            && !self.alipay_private_key.trim().is_empty()
            && !self.alipay_public_key.trim().is_empty()
    }

    pub fn epay_configured(&self) -> bool {
        !self.epay_gateway.trim().is_empty()
            && !self.epay_pid.trim().is_empty()
            && !self.epay_key.trim().is_empty()
    }

    /// 某个支付渠道是否可用：余额始终可用；支付宝当面付 / 易支付需要对应配置；mock 仅非生产。
    pub fn pay_channel_enabled(&self, channel: &str) -> bool {
        match channel {
            "alipay_f2f" => self.alipay_configured(),
            "epay" => self.epay_configured(),
            "balance" => true,
            "mock" => self.pay_mock,
            _ => false,
        }
    }
}

/// 环境变量里的 PEM 密钥：支持 `\n` 转义换行；也接受纯 base64（自动补 PEM 头）。
pub(crate) fn normalize_pem_env(raw: &str, private: bool) -> String {
    let v = raw.trim().replace("\\n", "\n");
    if v.contains("-----BEGIN") {
        return v;
    }
    let compact: String = v.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() {
        return String::new();
    }
    if private {
        format!("-----BEGIN PRIVATE KEY-----\n{compact}\n-----END PRIVATE KEY-----")
    } else {
        format!("-----BEGIN PUBLIC KEY-----\n{compact}\n-----END PUBLIC KEY-----")
    }
}

/// 读取或自动生成 CK 加密密钥文件（首次生成 32 字节随机 hex，权限 0600，重启复用）。
fn load_or_create_secret_file(path: &std::path::Path) -> Result<String, String> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        let trimmed = existing.trim().to_string();
        if !trimmed.is_empty() {
            return Ok(trimmed);
        }
    }
    let secret = hex::encode(rand::random::<[u8; 32]>());
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
        }
    }
    std::fs::write(path, format!("{secret}\n")).map_err(|e| format!("写入失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_file_is_generated_then_reused() {
        let dir = std::env::temp_dir().join(format!("kuki_cfg_test_{}", rand::random::<u32>()));
        let path = dir.join("nested").join("ck_encryption_key");
        let first = load_or_create_secret_file(&path).expect("generate secret file");
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        let second = load_or_create_secret_file(&path).expect("reuse secret file");
        assert_eq!(first, second);
        std::fs::write(&path, "  my-explicit-key  \n").unwrap();
        assert_eq!(load_or_create_secret_file(&path).unwrap(), "my-explicit-key");
        let _ = std::fs::remove_dir_all(&dir);

    }

    #[test]
    fn database_url_resolution_and_masking() {
        // 显式 DATABASE_URL 优先
        let explicit = resolve_database_url(
            Some("postgres://u:p@db:5432/x".to_string()),
            Some("ignored".to_string()),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(explicit, "postgres://u:p@db:5432/x");
        // 未设置时按 PG* 自动对接本机 PostgreSQL
        let auto = resolve_database_url(None, None, None, None, None, None).unwrap();
        assert_eq!(auto, "postgres://postgres@127.0.0.1:5432/kuki");
        let custom = resolve_database_url(
            None,
            Some("db.local".to_string()),
            Some("6543".to_string()),
            Some("panel".to_string()),
            Some("p@ss:/?#".to_string()),
            Some("panel_db".to_string()),
        )
        .unwrap();
        assert_eq!(
            custom,
            "postgres://panel:p%40ss%3A%2F%3F%23@db.local:6543/panel_db"
        );
        assert!(resolve_database_url(
            None,
            None,
            Some("notaport".to_string()),
            None,
            None,
            None
        )
        .is_err());
        let ipv6 =
            resolve_database_url(None, Some("::1".to_string()), None, None, None, None).unwrap();
        assert!(ipv6.starts_with("postgres://postgres@[::1]:5432/"));
        assert_eq!(
            mask_database_url("postgres://postgres:secret@db:5432/kuki"),
            "postgres://postgres:***@db:5432/kuki"
        );
        assert_eq!(
            mask_database_url("postgres://postgres@127.0.0.1:5432/kuki"),
            "postgres://postgres@127.0.0.1:5432/kuki"
        );
    }

    #[test]
    fn saved_db_config_roundtrip_and_priority() {
        let dir = std::env::temp_dir().join(format!("kuki_cfg_db_{}", rand::random::<u32>()));
        let path = saved_db_config_path(&dir.to_string_lossy());
        // 无保存配置：优先 DATABASE_URL
        let (url, src) = resolve_database_source(
            path.clone(),
            false,
            Some("postgres://u:p@envhost:5432/envdb".to_string()),
            Some("pghost".to_string()),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(url, "postgres://u:p@envhost:5432/envdb");
        assert_eq!(src, "env");
        // 无 DATABASE_URL：按 PG* 自动拼装
        let (url2, src2) = resolve_database_source(
            path.clone(),
            false,
            None,
            Some("127.0.0.1".to_string()),
            Some("5432".to_string()),
            Some("postgres".to_string()),
            Some("pw".to_string()),
            Some("panel".to_string()),
        )
        .unwrap();
        assert_eq!(url2, "postgres://postgres:pw@127.0.0.1:5432/panel");
        assert_eq!(src2, "pg_env");
        // 两者都没有：默认本机
        let (url3, src3) =
            resolve_database_source(path.clone(), false, None, None, None, None, None, None)
                .unwrap();
        assert_eq!(url3, "postgres://postgres@127.0.0.1:5432/kuki");
        assert_eq!(src3, "default");

        // 保存自定义连接 → 重启后优先使用保存的配置
        let cfg = SavedDbConfig {
            host: "db.internal".to_string(),
            port: 5433,
            database: "panel_db".to_string(),
            user: "panel".to_string(),
            password: "s3cret".to_string(),
        };
        save_db_config(&path, &cfg).expect("save db config");
        assert!(cfg.has_password());
        let loaded = load_saved_db_config(&path).expect("load saved config");
        assert_eq!(loaded, cfg);
        let (url4, src4) = resolve_database_source(
            path.clone(),
            false,
            Some("postgres://u:p@envhost:5432/envdb".to_string()),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(url4, "postgres://panel:s3cret@db.internal:5433/panel_db");
        assert_eq!(src4, "saved");
        // IGNORE_SAVED_DB=1 时忽略保存的配置
        let (url5, src5) = resolve_database_source(
            path.clone(),
            true,
            Some("postgres://u:p@envhost:5432/envdb".to_string()),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(url5, "postgres://u:p@envhost:5432/envdb");
        assert_eq!(src5, "env");
        // 清除配置
        assert!(clear_saved_db_config(&path).unwrap());
        assert!(!clear_saved_db_config(&path).unwrap());
        assert!(load_saved_db_config(&path).is_none());
        let _ = std::fs::remove_dir_all(&dir);
        // 非法配置与保留库名
        let bad = SavedDbConfig {
            host: " ".to_string(),
            port: 5432,
            database: "kuki".to_string(),
            user: "postgres".to_string(),
            password: String::new(),
        };
        assert!(validate_saved_db_config(&bad).is_err());
        assert!(can_auto_create_database("kuki"));
        assert!(can_auto_create_database("panel_db-1"));
        assert!(!can_auto_create_database("postgres"));
        assert!(!can_auto_create_database("template1"));
        assert!(!can_auto_create_database("bad name"));
        assert!(!can_auto_create_database(""));
    }
}
