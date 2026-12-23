use std::env;

use crate::cloud;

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
        let expose_reset_token = env_bool("EXPOSE_RESET_TOKEN").unwrap_or(!is_prod);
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
        })
    }
}
