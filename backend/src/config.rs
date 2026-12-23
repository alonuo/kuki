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
///    `PGPASSWORD` 默认空、`PGDATABASE` 默认 `user_panel`。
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
    let database = pg_database.unwrap_or_else(|| "user_panel".to_string());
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

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let database_url = resolve_database_url(
            env_non_empty("DATABASE_URL"),
            env_non_empty("PGHOST"),
            env_non_empty("PGPORT"),
            env_non_empty("PGUSER"),
            env_non_empty("PGPASSWORD"),
            env_non_empty("PGDATABASE"),
        )?;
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

        let data_dir = env::var("DATA_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "./data".to_string());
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
fn normalize_pem_env(raw: &str, private: bool) -> String {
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
        let dir = std::env::temp_dir().join(format!("up_cfg_test_{}", rand::random::<u32>()));
        let path = dir.join("nested").join("ck_encryption_key");
        let first = load_or_create_secret_file(&path).expect("generate secret file");
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        let second = load_or_create_secret_file(&path).expect("reuse secret file");
        assert_eq!(first, second);
        std::fs::write(&path, "  my-explicit-key  \n").unwrap();
        assert_eq!(load_or_create_secret_file(&path).unwrap(), "my-explicit-key");
        let _ = std::fs::remove_dir_all(&dir);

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
        assert_eq!(auto, "postgres://postgres@127.0.0.1:5432/user_panel");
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
            mask_database_url("postgres://postgres:secret@db:5432/user_panel"),
            "postgres://postgres:***@db:5432/user_panel"
        );
        assert_eq!(
            mask_database_url("postgres://postgres@127.0.0.1:5432/user_panel"),
            "postgres://postgres@127.0.0.1:5432/user_panel"
        );
    }
    }
}
