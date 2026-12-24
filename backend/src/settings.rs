//! 管理员专属面板设置：保存于数据库 system_settings 表，支持热更新到 AppState.config。
//! 敏感字段（TMDB Key / SMTP 密码 / 支付密钥）使用 CK 加密密钥 AES-256-GCM 加密后存储。

use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::{cloud, config::Config, error::ApiError, mail::SmtpConfig};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoredSettings {
    pub app_base_url: Option<String>,
    pub pay_notify_base_url: Option<String>,
    pub cookie_secure: Option<bool>,
    pub expose_reset_token: Option<bool>,
    pub trust_proxy_headers: Option<bool>,
    pub login_rate_limit_max: Option<i64>,
    pub login_rate_limit_window_secs: Option<i64>,
    pub tmdb_api_key_enc: Option<String>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_tls: Option<String>,
    pub smtp_username: Option<String>,
    pub smtp_password_enc: Option<String>,
    pub smtp_from: Option<String>,
    pub alipay_app_id: Option<String>,
    pub alipay_private_key_enc: Option<String>,
    pub alipay_public_key: Option<String>,
    pub alipay_gateway: Option<String>,
    pub epay_gateway: Option<String>,
    pub epay_pid: Option<String>,
    pub epay_key_enc: Option<String>,
}

/// 供管理页面读取的配置（不返回任何密钥明文/密文，只返回是否已配置）。
#[derive(Debug, Clone, Serialize)]
pub struct SettingsDto {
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

/// 面板提交的更新请求。非密钥字段全部提交；密钥字段留空表示保持不变，清除请用 clear_secrets。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SettingsInput {
    pub app_base_url: Option<String>,
    pub pay_notify_base_url: Option<String>,
    pub cookie_secure: Option<bool>,
    pub expose_reset_token: Option<bool>,
    pub trust_proxy_headers: Option<bool>,
    pub login_rate_limit_max: Option<i64>,
    pub login_rate_limit_window_secs: Option<i64>,
    pub tmdb_api_key: Option<String>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_tls: Option<String>,
    pub smtp_username: Option<String>,
    pub smtp_password: Option<String>,
    pub smtp_from: Option<String>,
    pub alipay_app_id: Option<String>,
    pub alipay_private_key: Option<String>,
    pub alipay_public_key: Option<String>,
    pub alipay_gateway: Option<String>,
    pub epay_gateway: Option<String>,
    pub epay_pid: Option<String>,
    pub epay_key: Option<String>,
    #[serde(default)]
    pub clear_secrets: Vec<String>,
}

pub async fn load(pool: &PgPool) -> Result<StoredSettings, ApiError> {
    let row: Option<(serde_json::Value,)> =
        sqlx::query_as("SELECT settings FROM system_settings WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    let Some((value,)) = row else {
        return Ok(StoredSettings::default());
    };
    Ok(serde_json::from_value(value).unwrap_or_default())
}

pub async fn save(
    pool: &PgPool,
    stored: &StoredSettings,
    updated_by: Option<i64>,
) -> Result<(), ApiError> {
    let value = serde_json::to_value(stored)
        .map_err(|e| ApiError::internal(format!("序列化系统设置失败：{e}")))?;
    sqlx::query(
        "INSERT INTO system_settings (id, settings, updated_at, updated_by) VALUES (1, $1, now(), $2) \
         ON CONFLICT (id) DO UPDATE SET settings = EXCLUDED.settings, updated_at = now(), updated_by = EXCLUDED.updated_by",
    )
    .bind(value)
    .bind(updated_by)
    .execute(pool)
    .await?;
    Ok(())
}

pub fn to_dto(cfg: &Config, stored: &StoredSettings) -> SettingsDto {
    let (smtp_host, smtp_port, smtp_tls, smtp_username, smtp_from, smtp_password_set) =
        match cfg.smtp.as_ref() {
            Some(s) => (
                s.host.clone(),
                s.port,
                s.tls.clone(),
                s.username.clone(),
                s.from.clone(),
                !s.password.is_empty(),
            ),
            None => (
                stored.smtp_host.clone().unwrap_or_default(),
                stored.smtp_port.unwrap_or(465),
                stored.smtp_tls.clone().unwrap_or_else(|| "tls".into()),
                stored.smtp_username.clone().unwrap_or_default(),
                stored.smtp_from.clone().unwrap_or_default(),
                false,
            ),
        };
    SettingsDto {
        app_base_url: cfg.app_base_url.clone(),
        pay_notify_base_url: cfg.pay_notify_base_url.clone(),
        cookie_secure: cfg.cookie_secure,
        expose_reset_token: cfg.expose_reset_token,
        trust_proxy_headers: cfg.trust_proxy_headers,
        login_rate_limit_max: cfg.login_rate_limit_max,
        login_rate_limit_window_secs: cfg.login_rate_limit_window_secs,
        tmdb_api_key_set: cfg
            .tmdb_api_key
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false),
        smtp_host,
        smtp_port,
        smtp_tls,
        smtp_username,
        smtp_from,
        smtp_password_set,
        alipay_app_id: cfg.alipay_app_id.clone(),
        alipay_public_key: cfg.alipay_public_key.clone(),
        alipay_gateway: cfg.alipay_gateway.clone(),
        alipay_private_key_set: !cfg.alipay_private_key.trim().is_empty(),
        epay_gateway: cfg.epay_gateway.clone(),
        epay_pid: cfg.epay_pid.clone(),
        epay_key_set: !cfg.epay_key.trim().is_empty(),
    }
}

fn encrypt(cfg: &Config, value: &str) -> Result<String, ApiError> {
    cloud::encrypt_cookie(&cfg.ck_secret, value)
}

fn decrypt(cfg: &Config, enc: &str) -> Option<String> {
    cloud::decrypt_cookie(&cfg.ck_secret, enc)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn normalized_base_url(raw: &str, field: &str) -> Result<String, ApiError> {
    let value = raw.trim().trim_end_matches('/').to_string();
    if value.is_empty() {
        return Err(ApiError::bad_request(format!("{field} 不能为空")));
    }
    if !(value.starts_with("http://") || value.starts_with("https://")) {
        return Err(ApiError::bad_request(format!(
            "{field} 必须以 http:// 或 https:// 开头"
        )));
    }
    Ok(value)
}

pub fn patch(
    stored: &mut StoredSettings,
    input: &SettingsInput,
    cfg: &Config,
) -> Result<(), ApiError> {
    if let Some(v) = &input.app_base_url {
        stored.app_base_url = Some(normalized_base_url(v, "面板地址 APP_BASE_URL")?);
    }
    if let Some(v) = &input.pay_notify_base_url {
        let v = v.trim().trim_end_matches('/');
        if !v.is_empty() && !(v.starts_with("http://") || v.starts_with("https://")) {
            return Err(ApiError::bad_request(
                "支付回调地址必须以 http:// 或 https:// 开头（留空则跟随面板地址）",
            ));
        }
        stored.pay_notify_base_url = Some(v.to_string());
    }
    if let Some(v) = input.cookie_secure {
        stored.cookie_secure = Some(v);
    }
    if let Some(v) = input.expose_reset_token {
        stored.expose_reset_token = Some(v);
    }
    if let Some(v) = input.trust_proxy_headers {
        stored.trust_proxy_headers = Some(v);
    }
    if let Some(v) = input.login_rate_limit_max {
        if !(1..=100).contains(&v) {
            return Err(ApiError::bad_request("登录失败次数上限需为 1-100"));
        }
        stored.login_rate_limit_max = Some(v);
    }
    if let Some(v) = input.login_rate_limit_window_secs {
        if !(10..=86_400).contains(&v) {
            return Err(ApiError::bad_request("登录限流窗口需为 10-86400 秒"));
        }
        stored.login_rate_limit_window_secs = Some(v);
    }
    if let Some(v) = &input.smtp_host {
        stored.smtp_host = Some(v.trim().to_string());
    }
    if let Some(v) = input.smtp_port {
        if v == 0 {
            return Err(ApiError::bad_request("SMTP 端口不合法"));
        }
        stored.smtp_port = Some(v);
    }
    if let Some(v) = &input.smtp_tls {
        let tls = v.trim().to_ascii_lowercase();
        if !matches!(tls.as_str(), "tls" | "starttls" | "none" | "") {
            return Err(ApiError::bad_request("SMTP TLS 仅支持 tls / starttls / none"));
        }
        stored.smtp_tls = Some(tls);
    }
    if let Some(v) = &input.smtp_username {
        stored.smtp_username = Some(v.trim().to_string());
    }
    if let Some(v) = &input.smtp_from {
        stored.smtp_from = Some(v.trim().to_string());
    }
    if let Some(v) = &input.alipay_app_id {
        stored.alipay_app_id = Some(v.trim().to_string());
    }
    if let Some(v) = &input.alipay_public_key {
        stored.alipay_public_key = Some(v.trim().to_string());
    }
    if let Some(v) = &input.alipay_gateway {
        let gw = v.trim().trim_end_matches('/');
        if !gw.is_empty() && !(gw.starts_with("http://") || gw.starts_with("https://")) {
            return Err(ApiError::bad_request("支付宝网关必须以 http:// 或 https:// 开头"));
        }
        stored.alipay_gateway = Some(gw.to_string());
    }
    if let Some(v) = &input.epay_gateway {
        let gw = v.trim().trim_end_matches('/');
        if !gw.is_empty() && !(gw.starts_with("http://") || gw.starts_with("https://")) {
            return Err(ApiError::bad_request("易支付网关必须以 http:// 或 https:// 开头"));
        }
        stored.epay_gateway = Some(gw.to_string());
    }
    if let Some(v) = &input.epay_pid {
        stored.epay_pid = Some(v.trim().to_string());
    }

    let is_clear = |name: &str| input.clear_secrets.iter().any(|s| s == name);
    // 密钥字段：显式清除 -> 加密空串（覆盖环境变量）；填写新值 -> 加密保存；留空 -> 保持不变
    if is_clear("tmdb_api_key") {
        stored.tmdb_api_key_enc = Some(encrypt(cfg, "")?);
    } else if let Some(v) = input.tmdb_api_key.as_deref() {
        let v = v.trim();
        if !v.is_empty() {
            stored.tmdb_api_key_enc = Some(encrypt(cfg, v)?);
        }
    }
    if is_clear("smtp_password") {
        stored.smtp_password_enc = Some(encrypt(cfg, "")?);
    } else if let Some(v) = input.smtp_password.as_deref() {
        let v = v.trim();
        if !v.is_empty() {
            stored.smtp_password_enc = Some(encrypt(cfg, v)?);
        }
    }
    if is_clear("alipay_private_key") {
        stored.alipay_private_key_enc = Some(encrypt(cfg, "")?);
    } else if let Some(v) = input.alipay_private_key.as_deref() {
        let v = v.trim();
        if !v.is_empty() {
            stored.alipay_private_key_enc = Some(encrypt(cfg, v)?);
        }
    }
    if is_clear("epay_key") {
        stored.epay_key_enc = Some(encrypt(cfg, "")?);
    } else if let Some(v) = input.epay_key.as_deref() {
        let v = v.trim();
        if !v.is_empty() {
            stored.epay_key_enc = Some(encrypt(cfg, v)?);
        }
    }
    Ok(())
}

pub fn apply(cfg: &mut Config, stored: &StoredSettings) {
    if let Some(v) = &stored.app_base_url {
        if !v.trim().is_empty() {
            cfg.app_base_url = v.trim().trim_end_matches('/').to_string();
        }
    }
    if let Some(v) = &stored.pay_notify_base_url {
        let v = v.trim().trim_end_matches('/');
        cfg.pay_notify_base_url = if v.is_empty() {
            cfg.app_base_url.clone()
        } else {
            v.to_string()
        };
    }
    if let Some(v) = stored.cookie_secure {
        cfg.cookie_secure = v;
    }
    if let Some(v) = stored.expose_reset_token {
        cfg.expose_reset_token = v;
    }
    if let Some(v) = stored.trust_proxy_headers {
        cfg.trust_proxy_headers = v;
    }
    if let Some(v) = stored.login_rate_limit_max {
        cfg.login_rate_limit_max = v.clamp(1, 100);
    }
    if let Some(v) = stored.login_rate_limit_window_secs {
        cfg.login_rate_limit_window_secs = v.clamp(10, 86_400);
    }
    if let Some(enc) = &stored.tmdb_api_key_enc {
        cfg.tmdb_api_key = decrypt(cfg, enc);
    }
    // SMTP：只要面板保存过任一 SMTP 字段，就按面板配置整体重建（满足三项才启用）
    let smtp_touched = stored.smtp_host.is_some()
        || stored.smtp_port.is_some()
        || stored.smtp_tls.is_some()
        || stored.smtp_username.is_some()
        || stored.smtp_from.is_some()
        || stored.smtp_password_enc.is_some();
    if smtp_touched {
        let cur = cfg.smtp.clone();
        let host = stored
            .smtp_host
            .clone()
            .or_else(|| cur.as_ref().map(|s| s.host.clone()))
            .unwrap_or_default()
            .trim()
            .to_string();
        let username = stored
            .smtp_username
            .clone()
            .or_else(|| cur.as_ref().map(|s| s.username.clone()))
            .unwrap_or_default()
            .trim()
            .to_string();
        let password = match &stored.smtp_password_enc {
            Some(enc) => decrypt(cfg, enc).unwrap_or_default(),
            None => cur.as_ref().map(|s| s.password.clone()).unwrap_or_default(),
        };
        let port = stored
            .smtp_port
            .or_else(|| cur.as_ref().map(|s| s.port))
            .unwrap_or(465);
        let tls = stored
            .smtp_tls
            .clone()
            .or_else(|| cur.as_ref().map(|s| s.tls.clone()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if port == 465 {
                    "tls".into()
                } else {
                    "starttls".into()
                }
            });
        let from = stored
            .smtp_from
            .clone()
            .or_else(|| cur.as_ref().map(|s| s.from.clone()))
            .unwrap_or_default()
            .trim()
            .to_string();
        cfg.smtp = if !host.is_empty() && !username.is_empty() && !password.is_empty() {
            Some(SmtpConfig {
                host,
                port,
                username,
                password,
                from: if from.is_empty() {
                    stored
                        .smtp_username
                        .clone()
                        .unwrap_or_default()
                        .trim()
                        .to_string()
                } else {
                    from
                },
                tls,
            })
        } else {
            None
        };
    }
    if let Some(v) = &stored.alipay_app_id {
        cfg.alipay_app_id = v.trim().to_string();
    }
    if let Some(enc) = &stored.alipay_private_key_enc {
        let plain = decrypt(cfg, enc).unwrap_or_default();
        cfg.alipay_private_key = if plain.is_empty() {
            String::new()
        } else {
            crate::config::normalize_pem_env(&plain, true)
        };
    }
    if let Some(v) = &stored.alipay_public_key {
        let v = v.trim();
        cfg.alipay_public_key = if v.is_empty() {
            String::new()
        } else if v.contains("-----BEGIN") {
            v.to_string()
        } else {
            crate::config::normalize_pem_env(v, false)
        };
    }
    if let Some(v) = &stored.alipay_gateway {
        cfg.alipay_gateway = if v.trim().is_empty() {
            "https://openapi.alipay.com/gateway.do".to_string()
        } else {
            v.trim().trim_end_matches('/').to_string()
        };
    }
    if let Some(v) = &stored.epay_gateway {
        cfg.epay_gateway = v.trim().trim_end_matches('/').to_string();
    }
    if let Some(v) = &stored.epay_pid {
        cfg.epay_pid = v.trim().to_string();
    }
    if let Some(enc) = &stored.epay_key_enc {
        cfg.epay_key = decrypt(cfg, enc).unwrap_or_default();
    }
}

pub fn masked_summary(dto: &SettingsDto) -> String {
    format!(
        "TMDB={}，SMTP={}，支付宝={}，易支付={}",
        if dto.tmdb_api_key_set { "已配置" } else { "未配置" },
        if dto.smtp_password_set { "已配置" } else { "未配置" },
        if dto.alipay_private_key_set { "已配置" } else { "未配置" },
        if dto.epay_key_set { "已配置" } else { "未配置" },
    )
}
