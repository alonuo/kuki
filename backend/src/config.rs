use std::env;

use crate::{cloud, mail};

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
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
    /// 登录限流：窗口内允许的失败登录次数上限与窗口秒数
    pub login_rate_limit_max: i64,
    pub login_rate_limit_window_secs: i64,
    /// SMTP 配置；未配置时忘记密码走开发回退（令牌写日志 / 按 EXPOSE_RESET_TOKEN 返回）
    pub smtp: Option<mail::SmtpConfig>,
    /// 用于邮件正文中的面板地址
    pub app_base_url: String,
    /// 本地 STRM 媒体库根目录（所有同步任务的 local_dir 都相对它）
    pub strm_root_dir: String,
}

fn env_bool(name: &str) -> Option<bool> {
    env::var(name)
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let database_url = env::var("DATABASE_URL").map_err(|_| {
            "缺少环境变量 DATABASE_URL（例如 postgres://postgres:postgres@localhost:5432/user_panel）"
                .to_string()
        })?;
        let app_env = env::var("APP_ENV").unwrap_or_else(|_| "development".into());
        let port = env::var("PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(3000);
        let is_prod = app_env == "production";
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

        let ck_secret = match env::var("CK_ENCRYPTION_KEY") {
            Ok(value) if !value.trim().is_empty() => value,
            _ if is_prod => {
                return Err(
                    "生产环境必须设置 CK_ENCRYPTION_KEY（用于加密网盘 Cookie，任意高强度随机字符串）"
                        .to_string(),
                )
            }
            _ => cloud::DEV_FALLBACK_SECRET.to_string(),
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

        // 配置了 SMTP 时默认不在响应里回显重置令牌（开发/测试未配 SMTP 时默认回显，便于本地调试）
        let expose_reset_token = env_bool("EXPOSE_RESET_TOKEN").unwrap_or(!is_prod && smtp.is_none());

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

        Ok(Self {
            database_url,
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
            login_rate_limit_max,
            login_rate_limit_window_secs,
            smtp,
            app_base_url,
            strm_root_dir,
        })
    }
}
