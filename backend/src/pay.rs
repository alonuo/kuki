//! 支付与会员：VIP 套餐 / 充值档位、订单、余额与 VIP 权益，支付渠道：
//! - `alipay_f2f`：支付宝当面付（alipay.trade.precreate 二维码 + alipay.trade.query 查单 / 异步通知）
//! - `epay`：易支付兼容网关（MD5 签名，submit.php 跳转 + notify 回调）
//! - `balance`：余额支付（仅购买 VIP）
//! - `mock`：演示渠道（仅非生产，CI 冒烟测试用）
//!
//! 安全约定：金额永远取服务端套餐价格；回调必须验签并校验金额；结算幂等（status pending -> paid 唯一一次）。

use std::collections::BTreeMap;

use base64::Engine;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use md5::{Digest as Md5Digest, Md5};
use serde::Serialize;
use sha2::Sha256;
use sqlx::{FromRow, PgPool};

use crate::{audit, config::Config, error::ApiError, AppState};

pub const CHANNEL_ALIPAY: &str = "alipay_f2f";
pub const CHANNEL_EPAY: &str = "epay";
pub const CHANNEL_BALANCE: &str = "balance";
pub const CHANNEL_MOCK: &str = "mock";

pub const ORDER_TTL_MINUTES: i64 = 15;
const ORDER_GRACE_MINUTES: i64 = 30;

// ============================ 数据模型 ============================

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct VipPackage {
    pub id: i64,
    pub name: String,
    pub days: i32,
    pub price_cents: i64,
    pub description: String,
    pub enabled: bool,
    pub sort: i32,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct TopupPackage {
    pub id: i64,
    pub label: String,
    pub amount_cents: i64,
    pub bonus_cents: i64,
    pub enabled: bool,
    pub sort: i32,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct PayOrder {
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
    pub expires_at: DateTime<Utc>,
    pub paid_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

const ORDER_COLS: &str = "id, order_no, user_id, username, kind, package_id, package_name, amount_cents, bonus_cents, credit_days, channel, status, pay_url, trade_no, expires_at, paid_at, created_at";
const VIP_COLS: &str = "id, name, days, price_cents, description, enabled, sort";
const TOPUP_COLS: &str = "id, label, amount_cents, bonus_cents, enabled, sort";

// ============================ 金额与订单号 ============================

/// 分 -> 元（两位小数字符串，如 1500 -> "15.00"）。
pub fn yuan(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

/// 元（字符串，如 "15.0" / "15" / "15.00"）-> 分；非法格式返回 None。
pub fn yuan_to_cents(raw: &str) -> Option<i64> {
    let t = raw.trim().trim_start_matches('+');
    if t.is_empty() {
        return None;
    }
    let (int_part, frac_part) = match t.split_once('.') {
        Some((a, b)) => (a, b),
        None => (t, ""),
    };
    if int_part.is_empty() || !int_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if !frac_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let frac_digits: String = frac_part.chars().take(2).collect();
    let frac_padded = format!("{:0<2}", frac_digits);
    let frac: i64 = frac_padded.parse().ok()?;
    let int: i64 = int_part.parse().ok()?;
    int.checked_mul(100)?.checked_add(frac)
}

pub fn new_order_no() -> String {
    let ts = Utc::now().format("%Y%m%d%H%M%S");
    let rnd: u32 = rand::random::<u32>() % 1_000_000;
    format!("UP{ts}{rnd:06}")
}

// ============================ 易支付（EPay）签名 ============================

/// 易支付待签名串：参数按 key 升序，排除 sign / sign_type 与空值，k=v 用 & 连接。
pub fn epay_sign_content(params: &BTreeMap<String, String>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (k, v) in params {
        if k == "sign" || k == "sign_type" || v.is_empty() {
            continue;
        }
        parts.push(format!("{k}={v}"));
    }
    parts.join("&")
}

/// 易支付 MD5 签名：md5(待签名串 + KEY) 小写十六进制。
pub fn epay_sign(params: &BTreeMap<String, String>, key: &str) -> String {
    let content = format!("{}{}", epay_sign_content(params), key);
    let mut hasher = Md5::new();
    hasher.update(content.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn epay_verify(params: &BTreeMap<String, String>, key: &str) -> bool {
    match params.get("sign") {
        Some(sig) if !sig.is_empty() => epay_sign(params, key).eq_ignore_ascii_case(sig),
        _ => false,
    }
}

/// 生成易支付页面跳转地址（submit.php，GET 表单）。
pub fn epay_pay_url(cfg: &Config, order: &PayOrder) -> String {
    let mut params: BTreeMap<String, String> = BTreeMap::new();
    params.insert("pid".into(), cfg.epay_pid.clone());
    params.insert("type".into(), "alipay".into());
    params.insert("out_trade_no".into(), order.order_no.clone());
    params.insert(
        "notify_url".into(),
        format!("{}/api/pay/notify/epay", cfg.pay_notify_base_url),
    );
    params.insert(
        "return_url".into(),
        format!("{}/?pay_order={}", cfg.app_base_url, order.order_no),
    );
    params.insert("name".into(), order.package_name.clone());
    params.insert("money".into(), yuan(order.amount_cents));
    let sign = epay_sign(&params, &cfg.epay_key);
    params.insert("sign".into(), sign);
    params.insert("sign_type".into(), "MD5".into());
    let query: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", crate::tmdb::url_encode(k), crate::tmdb::url_encode(v)))
        .collect();
    format!(
        "{}/submit.php?{}",
        cfg.epay_gateway.trim_end_matches('/'),
        query.join("&")
    )
}

// ============================ 支付宝 RSA2 签名 / 验签 ============================

/// 支付宝待签名串：参数按 key 升序，排除 sign、exclude 列表与空值，k=v 用 & 连接。
/// 请求签名时 exclude 传空（sign_type 参与签名）；异步通知验签时 exclude 传 ["sign_type"]。
pub fn alipay_sign_content(params: &BTreeMap<String, String>, exclude: &[&str]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (k, v) in params {
        if k == "sign" || exclude.contains(&k.as_str()) || v.is_empty() {
            continue;
        }
        parts.push(format!("{k}={v}"));
    }
    parts.join("&")
}

fn load_private_key(pem: &str) -> Result<rsa::RsaPrivateKey, String> {
    use rsa::pkcs1::DecodeRsaPrivateKey;
    use rsa::pkcs8::DecodePrivateKey;
    if let Ok(k) = rsa::RsaPrivateKey::from_pkcs8_pem(pem) {
        return Ok(k);
    }
    if let Ok(k) = rsa::RsaPrivateKey::from_pkcs1_pem(pem) {
        return Ok(k);
    }
    Err("支付宝应用私钥无法解析（需 PKCS#8 或 PKCS#1 PEM）".to_string())
}

fn load_public_key(pem: &str) -> Result<rsa::RsaPublicKey, String> {
    use rsa::pkcs1::DecodeRsaPublicKey;
    use rsa::pkcs8::DecodePublicKey;
    if let Ok(k) = rsa::RsaPublicKey::from_public_key_pem(pem) {
        return Ok(k);
    }
    if let Ok(k) = rsa::RsaPublicKey::from_pkcs1_pem(pem) {
        return Ok(k);
    }
    Err("支付宝公钥无法解析（需 PKIX PUBLIC KEY 或 PKCS#1 PEM）".to_string())
}

/// RSA2（SHA256withRSA）签名，返回 Base64。
pub fn alipay_sign(private_key_pem: &str, content: &str) -> Result<String, String> {
    use rsa::signature::{SignatureEncoding, Signer};
    let key = load_private_key(private_key_pem)?;
    let signing_key = rsa::pkcs1v15::SigningKey::<Sha256>::new(key);
    let sig = signing_key.sign(content.as_bytes());
    Ok(base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()))
}

/// RSA2 验签。
pub fn alipay_verify(public_key_pem: &str, content: &str, sign_b64: &str) -> Result<bool, String> {
    use rsa::signature::Verifier;
    let key = load_public_key(public_key_pem)?;
    let verifying = rsa::pkcs1v15::VerifyingKey::<Sha256>::new(key);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(sign_b64.trim())
        .map_err(|e| format!("签名 Base64 解码失败：{e}"))?;
    let sig = rsa::pkcs1v15::Signature::try_from(bytes.as_slice())
        .map_err(|e| format!("签名格式无效：{e:?}"))?;
    Ok(verifying.verify(content.as_bytes(), &sig).is_ok())
}

/// 异步通知参数验签：去掉 sign 与 sign_type 后拼接待验签串，用支付宝公钥验证 sign。
pub fn alipay_verify_notify(
    public_key_pem: &str,
    params: &BTreeMap<String, String>,
) -> Result<bool, String> {
    let sign = match params.get("sign") {
        Some(s) if !s.is_empty() => s.clone(),
        _ => return Ok(false),
    };
    let content = alipay_sign_content(params, &["sign_type"]);
    alipay_verify(public_key_pem, &content, &sign)
}

// ============================ 支付宝网关请求 ============================

async fn alipay_request(
    cfg: &Config,
    method: &str,
    biz: serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    let mut params: BTreeMap<String, String> = BTreeMap::new();
    params.insert("app_id".into(), cfg.alipay_app_id.trim().to_string());
    params.insert("method".into(), method.into());
    params.insert("format".into(), "JSON".into());
    params.insert("charset".into(), "utf-8".into());
    params.insert("sign_type".into(), "RSA2".into());
    let beijing = chrono::FixedOffset::east_opt(8 * 3600).expect("UTC+8 偏移有效");
    params.insert(
        "timestamp".into(),
        chrono::Utc::now()
            .with_timezone(&beijing)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
    );
    params.insert("version".into(), "1.0".into());
    params.insert("biz_content".into(), biz.to_string());
    if method == "alipay.trade.precreate" {
        params.insert(
            "notify_url".into(),
            format!("{}/api/pay/notify/alipay", cfg.pay_notify_base_url),
        );
    }
    let content = alipay_sign_content(&params, &[]);
    let sign = alipay_sign(&cfg.alipay_private_key, &content)
        .map_err(|e| ApiError::internal(format!("支付宝签名失败：{e}")))?;
    params.insert("sign".into(), sign);

    let client = crate::http::client(20)
        .map_err(|e| ApiError::internal(format!("初始化 HTTP 客户端失败：{e}")))?;
    let resp = client
        .post(&cfg.alipay_gateway)
        .header("Accept", "application/json")
        .form(&params)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求支付宝网关失败：{e}")))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let brief: String = text.chars().take(200).collect();
        return Err(ApiError::BadGateway(format!(
            "支付宝网关返回 HTTP {}：{brief}",
            status.as_u16()
        )));
    }
    let root: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| ApiError::BadGateway(format!("解析支付宝响应失败：{e}")))?;
    let node_name = format!("{}_response", method.replace('.', "_"));
    let node = root
        .get(&node_name)
        .cloned()
        .ok_or_else(|| ApiError::BadGateway(format!("支付宝响应缺少 {node_name}")))?;
    let code = node.get("code").and_then(|v| v.as_str()).unwrap_or("");
    if code != "10000" {
        let msg = node
            .get("sub_msg")
            .or_else(|| node.get("msg"))
            .and_then(|v| v.as_str())
            .unwrap_or("未知错误");
        return Err(ApiError::BadGateway(format!(
            "支付宝接口返回错误：{msg}（code={code}）"
        )));
    }
    Ok(node)
}

/// 当面付预下单，返回二维码内容（qr_code，内容为 https://qr.alipay.com/...）。
pub async fn alipay_precreate(
    cfg: &Config,
    order_no: &str,
    amount_cents: i64,
    subject: &str,
) -> Result<String, ApiError> {
    let biz = serde_json::json!({
        "out_trade_no": order_no,
        "total_amount": yuan(amount_cents),
        "subject": subject,
        "timeout_express": format!("{ORDER_TTL_MINUTES}m")
    });
    let node = alipay_request(cfg, "alipay.trade.precreate", biz).await?;
    let qr = node
        .get("qr_code")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if qr.is_empty() {
        return Err(ApiError::BadGateway(
            "支付宝未返回二维码内容（qr_code 为空）".to_string(),
        ));
    }
    Ok(qr)
}

pub struct AlipayTradeState {
    pub trade_status: String,
    pub trade_no: String,
    /// 支付宝返回的订单总金额（元字符串，如 "15.00"），用于查单兜底结算前核对金额
    pub total_amount: String,
}

/// 当面付主动查单（用户在二维码页支付后，前端轮询订单时触发）。
pub async fn alipay_query(cfg: &Config, order_no: &str) -> Result<AlipayTradeState, ApiError> {
    let biz = serde_json::json!({ "out_trade_no": order_no });
    let node = alipay_request(cfg, "alipay.trade.query", biz).await?;
    Ok(AlipayTradeState {
        trade_status: node
            .get("trade_status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        trade_no: node
            .get("trade_no")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        total_amount: node
            .get("total_amount")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    })
}

/// 将字符串生成 SVG 二维码（供前端直接内嵌显示）。
pub fn qr_svg(content: &str) -> Result<String, ApiError> {
    use qrcode::{render::svg, EcLevel, QrCode};
    if content.trim().is_empty() {
        return Err(ApiError::bad_request("二维码内容不能为空"));
    }
    let code = QrCode::with_error_correction_level(content.as_bytes(), EcLevel::M)
        .map_err(|e| ApiError::internal(format!("生成二维码失败：{e}")))?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(240, 240)
        .quiet_zone(true)
        .build())
}

// ============================ 套餐读写 ============================

pub async fn list_vip_packages(pool: &PgPool, only_enabled: bool) -> Result<Vec<VipPackage>, ApiError> {
    let sql = if only_enabled {
        format!("SELECT {VIP_COLS} FROM vip_packages WHERE enabled = true ORDER BY sort ASC, id ASC")
    } else {
        format!("SELECT {VIP_COLS} FROM vip_packages ORDER BY sort ASC, id ASC")
    };
    let rows: Vec<VipPackage> = sqlx::query_as(&sql).fetch_all(pool).await?;
    Ok(rows)
}

pub async fn load_vip_package(pool: &PgPool, id: i64) -> Result<VipPackage, ApiError> {
    let sql = format!("SELECT {VIP_COLS} FROM vip_packages WHERE id = $1");
    let row: Option<VipPackage> = sqlx::query_as(&sql).bind(id).fetch_optional(pool).await?;
    row.ok_or_else(|| ApiError::not_found("VIP 套餐不存在"))
}

pub async fn list_topup_packages(
    pool: &PgPool,
    only_enabled: bool,
) -> Result<Vec<TopupPackage>, ApiError> {
    let sql = if only_enabled {
        format!("SELECT {TOPUP_COLS} FROM topup_packages WHERE enabled = true ORDER BY sort ASC, id ASC")
    } else {
        format!("SELECT {TOPUP_COLS} FROM topup_packages ORDER BY sort ASC, id ASC")
    };
    let rows: Vec<TopupPackage> = sqlx::query_as(&sql).fetch_all(pool).await?;
    Ok(rows)
}

pub async fn load_topup_package(pool: &PgPool, id: i64) -> Result<TopupPackage, ApiError> {
    let sql = format!("SELECT {TOPUP_COLS} FROM topup_packages WHERE id = $1");
    let row: Option<TopupPackage> = sqlx::query_as(&sql).bind(id).fetch_optional(pool).await?;
    row.ok_or_else(|| ApiError::not_found("充值档位不存在"))
}

#[derive(Debug, Clone)]
pub struct VipPackageInput {
    pub name: String,
    pub days: i32,
    pub price_cents: i64,
    pub description: String,
    pub enabled: bool,
    pub sort: i32,
}

impl VipPackageInput {
    pub fn trimmed(mut self) -> Self {
        self.name = self.name.trim().to_string();
        self.description = self.description.trim().to_string();
        self
    }

    pub fn validate(&self) -> Result<(), ApiError> {
        let n = self.name.chars().count();
        if n == 0 || n > 40 {
            return Err(ApiError::bad_request("套餐名称长度需为 1-40 个字符"));
        }
        if !(1..=3650).contains(&self.days) {
            return Err(ApiError::bad_request("VIP 天数需为 1-3650"));
        }
        if !(1..=100_000_000).contains(&self.price_cents) {
            return Err(ApiError::bad_request(
                "价格（分）需为 1-100000000（即 0.01 元 ~ 100 万元）",
            ));
        }
        if self.description.chars().count() > 200 {
            return Err(ApiError::bad_request("套餐描述最多 200 个字符"));
        }
        if !(-100_000..=100_000).contains(&self.sort) {
            return Err(ApiError::bad_request("排序值需在 -100000 到 100000 之间"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct TopupPackageInput {
    pub label: String,
    pub amount_cents: i64,
    pub bonus_cents: i64,
    pub enabled: bool,
    pub sort: i32,
}

impl TopupPackageInput {
    pub fn trimmed(mut self) -> Self {
        self.label = self.label.trim().to_string();
        self
    }

    pub fn validate(&self) -> Result<(), ApiError> {
        let n = self.label.chars().count();
        if n == 0 || n > 40 {
            return Err(ApiError::bad_request("充值档位名称长度需为 1-40 个字符"));
        }
        if !(1..=100_000_000).contains(&self.amount_cents) {
            return Err(ApiError::bad_request(
                "充值金额（分）需为 1-100000000（即 0.01 元 ~ 100 万元）",
            ));
        }
        if !(0..=100_000_000).contains(&self.bonus_cents) {
            return Err(ApiError::bad_request("赠送金额（分）需为 0-100000000"));
        }
        if !(-100_000..=100_000).contains(&self.sort) {
            return Err(ApiError::bad_request("排序值需在 -100000 到 100000 之间"));
        }
        Ok(())
    }
}

// ============================ 钱包与订单读写 ============================

pub async fn user_wallet(
    pool: &PgPool,
    user_id: i64,
) -> Result<(i64, Option<DateTime<Utc>>), ApiError> {
    let row: Option<(i64, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT balance_cents, vip_expires_at FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    row.ok_or_else(|| ApiError::not_found("用户不存在"))
}

pub async fn load_order_by_no(pool: &PgPool, order_no: &str) -> Result<PayOrder, ApiError> {
    let sql = format!("SELECT {ORDER_COLS} FROM pay_orders WHERE order_no = $1");
    let row: Option<PayOrder> = sqlx::query_as(&sql).bind(order_no).fetch_optional(pool).await?;
    row.ok_or_else(|| ApiError::not_found("订单不存在"))
}

pub async fn list_user_orders(
    pool: &PgPool,
    user_id: i64,
    limit: i64,
) -> Result<Vec<PayOrder>, ApiError> {
    let limit = limit.clamp(1, 100);
    let sql = format!(
        "SELECT {ORDER_COLS} FROM pay_orders WHERE user_id = $1 ORDER BY id DESC LIMIT $2"
    );
    let rows: Vec<PayOrder> = sqlx::query_as(&sql)
        .bind(user_id)
        .bind(limit)
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

pub async fn list_admin_orders(
    pool: &PgPool,
    status: Option<&str>,
    page: i64,
    limit: i64,
) -> Result<(Vec<PayOrder>, i64), ApiError> {
    let page = page.max(1);
    let limit = limit.clamp(1, 100);
    let offset = (page - 1) * limit;
    let status_filter = status.map(|s| s.trim()).filter(|s| !s.is_empty());
    let (rows, total): (Vec<PayOrder>, i64) = match status_filter {
        Some(st) => {
            let total: (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM pay_orders WHERE status = $1")
                    .bind(st)
                    .fetch_one(pool)
                    .await?;
            let sql = format!(
                "SELECT {ORDER_COLS} FROM pay_orders WHERE status = $1 ORDER BY id DESC LIMIT $2 OFFSET $3"
            );
            let rows: Vec<PayOrder> = sqlx::query_as(&sql)
                .bind(st)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await?;
            (rows, total.0)
        }
        None => {
            let total: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM pay_orders")
                .fetch_one(pool)
                .await?;
            let sql = format!(
                "SELECT {ORDER_COLS} FROM pay_orders ORDER BY id DESC LIMIT $1 OFFSET $2"
            );
            let rows: Vec<PayOrder> = sqlx::query_as(&sql)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await?;
            (rows, total.0)
        }
    };
    Ok((rows, total))
}

// ============================ 结算（幂等） ============================

/// 订单结算：pending -> paid 仅发生一次，并在同一事务中发放权益（VIP 延期 / 余额入账 + 流水）。
/// `channel_ok` 限定允许完成该订单的渠道（防止跨渠道伪造回调）。
pub async fn settle_order(
    pool: &PgPool,
    order_no: &str,
    trade_no: &str,
    channel_ok: &[&str],
) -> Result<PayOrder, ApiError> {
    let mut tx = pool.begin().await?;
    let select_sql = format!("SELECT {ORDER_COLS} FROM pay_orders WHERE order_no = $1 FOR UPDATE");
    let row: Option<PayOrder> = sqlx::query_as(&select_sql)
        .bind(order_no)
        .fetch_optional(&mut *tx)
        .await?;
    let order = row.ok_or_else(|| ApiError::not_found("订单不存在"))?;
    if order.status == "paid" {
        tx.commit().await?;
        return Ok(order);
    }
    if order.status != "pending" && order.status != "closed" {
        return Err(ApiError::bad_request("订单状态不允许结算"));
    }
    if !channel_ok.contains(&order.channel.as_str()) {
        return Err(ApiError::bad_request("订单支付渠道不匹配"));
    }

    if order.kind == "vip" {
        sqlx::query(
            "UPDATE users SET vip_expires_at = GREATEST(COALESCE(vip_expires_at, now()), now()) + make_interval(days => $1), updated_at = now() WHERE id = $2",
        )
        .bind(order.credit_days)
        .bind(order.user_id)
        .execute(&mut *tx)
        .await?;
    } else if order.kind == "topup" {
        let credit = order.amount_cents + order.bonus_cents;
        let updated_balance: Option<(i64,)> = sqlx::query_as(
            "UPDATE users SET balance_cents = balance_cents + $1, updated_at = now() WHERE id = $2 RETURNING balance_cents",
        )
        .bind(credit)
        .bind(order.user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((balance_after,)) = updated_balance else {
            return Err(ApiError::not_found("订单用户不存在"));
        };
        sqlx::query(
            "INSERT INTO balance_ledger (user_id, delta_cents, balance_after_cents, reason, order_no) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(order.user_id)
        .bind(credit)
        .bind(balance_after)
        .bind(format!(
            "余额充值 {} 元{}",
            yuan(order.amount_cents),
            if order.bonus_cents > 0 {
                format!("（赠送 {} 元）", yuan(order.bonus_cents))
            } else {
                String::new()
            }
        ))
        .bind(&order.order_no)
        .execute(&mut *tx)
        .await?;
    }

    let mut final_trade_no = trade_no.trim().to_string();
    if final_trade_no.is_empty() {
        final_trade_no = order.trade_no.clone();
    }
    let update_sql = format!(
        "UPDATE pay_orders SET status = 'paid', trade_no = $1, paid_at = now(), updated_at = now() WHERE order_no = $2 RETURNING {ORDER_COLS}"
    );
    let paid: PayOrder = sqlx::query_as(&update_sql)
        .bind(&final_trade_no)
        .bind(order_no)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;

    let detail = if paid.kind == "vip" {
        format!(
            "订单已支付：{}（VIP {} 天），金额 {} 元，渠道 {}，交易号 {}",
            paid.package_name,
            paid.credit_days,
            yuan(paid.amount_cents),
            paid.channel,
            paid.trade_no
        )
    } else {
        format!(
            "订单已支付：{}（余额到账 {} 元，含赠送 {} 元），渠道 {}，交易号 {}",
            paid.package_name,
            yuan(paid.amount_cents + paid.bonus_cents),
            yuan(paid.bonus_cents),
            paid.channel,
            paid.trade_no
        )
    };
    audit::log(
        pool,
        Some(paid.user_id),
        &paid.username,
        "pay.order_paid",
        "pay",
        &paid.order_no,
        &detail,
        "",
    )
    .await;
    Ok(paid)
}

// ============================ 创建订单 ============================

pub struct CreatedOrder {
    pub order: PayOrder,
    pub pay_type: String,
    pub qr_svg: Option<String>,
    pub pay_url: Option<String>,
}

/// 余额支付购买 VIP（事务内扣款 + 延期 + 写订单/流水，一步完成）。
#[allow(clippy::too_many_arguments)]
async fn pay_with_balance(
    state: &AppState,
    user_id: i64,
    username: &str,
    kind: &str,
    package_id: i64,
    package_name: &str,
    amount_cents: i64,
    credit_days: i32,
) -> Result<CreatedOrder, ApiError> {
    let order_no = new_order_no();
    let mut tx = state.pool.begin().await?;
    let deducted: Option<(i64,)> = sqlx::query_as(
        "UPDATE users SET balance_cents = balance_cents - $1, updated_at = now() WHERE id = $2 AND balance_cents >= $1 RETURNING balance_cents",
    )
    .bind(amount_cents)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((balance_after,)) = deducted else {
        return Err(ApiError::bad_request("余额不足，请先充值余额"));
    };
    sqlx::query(
        "UPDATE users SET vip_expires_at = GREATEST(COALESCE(vip_expires_at, now()), now()) + make_interval(days => $1), updated_at = now() WHERE id = $2",
    )
    .bind(credit_days)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    let insert_sql = format!(
        "INSERT INTO pay_orders (order_no, user_id, username, kind, package_id, package_name, amount_cents, bonus_cents, credit_days, channel, status, trade_no, expires_at, paid_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 0, $8, 'balance', 'paid', 'balance', $9, now()) RETURNING {ORDER_COLS}"
    );
    let order: PayOrder = sqlx::query_as(&insert_sql)
        .bind(&order_no)
        .bind(user_id)
        .bind(username)
        .bind(kind)
        .bind(package_id)
        .bind(package_name)
        .bind(amount_cents)
        .bind(credit_days)
        .bind(Utc::now())
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO balance_ledger (user_id, delta_cents, balance_after_cents, reason, order_no) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(user_id)
    .bind(-amount_cents)
    .bind(balance_after)
    .bind(format!("余额购买 {package_name}"))
    .bind(&order_no)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit::log(
        &state.pool,
        Some(user_id),
        username,
        "pay.order_paid",
        "pay",
        &order.order_no,
        &format!(
            "余额支付订单：{}（VIP {} 天），扣款 {} 元，余额剩余 {} 元",
            order.package_name,
            order.credit_days,
            yuan(order.amount_cents),
            yuan(balance_after)
        ),
        "",
    )
    .await;
    Ok(CreatedOrder {
        order,
        pay_type: "balance".to_string(),
        qr_svg: None,
        pay_url: None,
    })
}

pub async fn create_order(
    state: &AppState,
    user_id: i64,
    username: &str,
    kind: &str,
    package_id: i64,
    channel: &str,
) -> Result<CreatedOrder, ApiError> {
    let channel = channel.trim();
    if !matches!(
        channel,
        CHANNEL_ALIPAY | CHANNEL_EPAY | CHANNEL_BALANCE | CHANNEL_MOCK
    ) {
        return Err(ApiError::bad_request("不支持的支付渠道"));
    }
    if !state.config.pay_channel_enabled(channel) {
        return Err(ApiError::bad_request("该支付渠道未配置或未启用"));
    }
    if channel == CHANNEL_MOCK && (kind != "vip" && kind != "topup") {
        return Err(ApiError::bad_request("订单类型仅支持 vip 或 topup"));
    }

    let (package_name, amount_cents, bonus_cents, credit_days): (String, i64, i64, i32) =
        match kind {
            "vip" => {
                let p = load_vip_package(&state.pool, package_id).await?;
                if !p.enabled {
                    return Err(ApiError::bad_request("该 VIP 套餐已停用"));
                }
                (p.name, p.price_cents, 0, p.days)
            }
            "topup" => {
                let p = load_topup_package(&state.pool, package_id).await?;
                if !p.enabled {
                    return Err(ApiError::bad_request("该充值档位已停用"));
                }
                (p.label, p.amount_cents, p.bonus_cents, 0)
            }
            _ => {
                return Err(ApiError::bad_request(
                    "订单类型仅支持 vip（会员）或 topup（余额充值）",
                ))
            }
        };

    if channel == CHANNEL_BALANCE {
        if kind != "vip" {
            return Err(ApiError::bad_request(
                "余额支付仅支持购买 VIP 套餐（充值请使用支付宝或易支付）",
            ));
        }
        return pay_with_balance(
            state,
            user_id,
            username,
            kind,
            package_id,
            &package_name,
            amount_cents,
            credit_days,
        )
        .await;
    }

    let order_no = new_order_no();
    let expires_at = Utc::now() + ChronoDuration::minutes(ORDER_TTL_MINUTES);
    let insert_sql = format!(
        "INSERT INTO pay_orders (order_no, user_id, username, kind, package_id, package_name, amount_cents, bonus_cents, credit_days, channel, status, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'pending', $11) RETURNING {ORDER_COLS}"
    );
    let mut order: PayOrder = sqlx::query_as(&insert_sql)
        .bind(&order_no)
        .bind(user_id)
        .bind(username)
        .bind(kind)
        .bind(package_id)
        .bind(&package_name)
        .bind(amount_cents)
        .bind(bonus_cents)
        .bind(credit_days)
        .bind(channel)
        .bind(expires_at)
        .fetch_one(&state.pool)
        .await?;

    audit::log(
        &state.pool,
        Some(user_id),
        username,
        "pay.order_create",
        "pay",
        &order_no,
        &format!(
            "创建支付订单：{}（{kind}），金额 {} 元，渠道 {channel}",
            order.package_name,
            yuan(order.amount_cents)
        ),
        "",
    )
    .await;

    match channel {
        CHANNEL_ALIPAY => {
            let subject = if kind == "vip" {
                format!("{}（VIP {} 天）", order.package_name, order.credit_days)
            } else {
                format!("{}（余额 {} 元）", order.package_name, yuan(order.amount_cents))
            };
            match alipay_precreate(&state.config, &order.order_no, order.amount_cents, &subject).await
            {
                Ok(qr) => {
                    sqlx::query(
                        "UPDATE pay_orders SET pay_url = $1, updated_at = now() WHERE order_no = $2",
                    )
                    .bind(&qr)
                    .bind(&order.order_no)
                    .execute(&state.pool)
                    .await?;
                    let svg = qr_svg(&qr)?;
                    order.pay_url = qr;
                    Ok(CreatedOrder {
                        order,
                        pay_type: "qr".to_string(),
                        qr_svg: Some(svg),
                        pay_url: None,
                    })
                }
                Err(e) => {
                    let _ = sqlx::query(
                        "UPDATE pay_orders SET status = 'closed', updated_at = now() WHERE order_no = $1 AND status = 'pending'",
                    )
                    .bind(&order.order_no)
                    .execute(&state.pool)
                    .await;
                    Err(e)
                }
            }
        }
        CHANNEL_EPAY => {
            let url = epay_pay_url(&state.config, &order);
            sqlx::query(
                "UPDATE pay_orders SET pay_url = $1, updated_at = now() WHERE order_no = $2",
            )
            .bind(&url)
            .bind(&order.order_no)
            .execute(&state.pool)
            .await?;
            order.pay_url = url.clone();
            Ok(CreatedOrder {
                order,
                pay_type: "redirect".to_string(),
                qr_svg: None,
                pay_url: Some(url),
            })
        }
        CHANNEL_MOCK => Ok(CreatedOrder {
            order,
            pay_type: "mock".to_string(),
            qr_svg: None,
            pay_url: None,
        }),
        _ => Err(ApiError::bad_request("不支持的支付渠道")),
    }
}

// ============================ 订单状态刷新（查单） ============================

/// 查询订单最新状态：对支付宝当面付订单主动调 alipay.trade.query 兜底（异步通知可能延迟或丢失）；
/// 过期未付则自动关闭。其它渠道直接返回当前状态。
pub async fn refresh_order(state: &AppState, order: PayOrder) -> Result<PayOrder, ApiError> {
    if order.status != "pending" {
        return Ok(order);
    }
    // 先向支付宝查单确认是否已支付（即使超过宽限期也先查，防止漏掉已付款订单）
    if order.channel == CHANNEL_ALIPAY && state.config.alipay_configured() {
        match alipay_query(&state.config, &order.order_no).await {
            Ok(st) => {
                if st.trade_status == "TRADE_SUCCESS" || st.trade_status == "TRADE_FINISHED" {
                    let paid_cents = yuan_to_cents(&st.total_amount);
                    if paid_cents != Some(order.amount_cents) {
                        tracing::warn!(
                            order_no = %order.order_no,
                            expected_cents = order.amount_cents,
                            actual_cents = ?paid_cents,
                            "支付宝查单金额与订单不一致，拒绝自动结算"
                        );
                        return Ok(order);
                    }
                    return settle_order(
                        &state.pool,
                        &order.order_no,
                        &st.trade_no,
                        &[CHANNEL_ALIPAY],
                    )
                    .await;
                }
                if st.trade_status == "TRADE_CLOSED" {
                    sqlx::query(
                        "UPDATE pay_orders SET status = 'closed', updated_at = now() WHERE order_no = $1 AND status = 'pending'",
                    )
                    .bind(&order.order_no)
                    .execute(&state.pool)
                    .await?;
                    return load_order_by_no(&state.pool, &order.order_no).await;
                }
            }
            // 查单失败（例如用户尚未扫码：交易不存在）按待支付/过期判断处理
            Err(_) => {}
        }
    }
    if Utc::now() > order.expires_at + ChronoDuration::minutes(ORDER_GRACE_MINUTES) {
        sqlx::query(
            "UPDATE pay_orders SET status = 'closed', updated_at = now() WHERE order_no = $1 AND status = 'pending'",
        )
        .bind(&order.order_no)
        .execute(&state.pool)
        .await?;
        return load_order_by_no(&state.pool, &order.order_no).await;
    }
    Ok(order)
}

// ============================ 异步通知处理 ============================

fn params_map(pairs: Vec<(String, String)>) -> BTreeMap<String, String> {
    pairs.into_iter().collect()
}

/// 支付宝异步通知：验签 -> 校验 app_id / 金额 / 状态 -> 幂等结算。
pub async fn handle_alipay_notify(
    state: &AppState,
    pairs: Vec<(String, String)>,
) -> Result<(), ApiError> {
    if !state.config.alipay_configured() {
        return Err(ApiError::bad_request("支付宝渠道未配置"));
    }
    let params = params_map(pairs);
    let verified = alipay_verify_notify(&state.config.alipay_public_key, &params)
        .map_err(|e| ApiError::bad_request(format!("验签失败：{e}")))?;
    if !verified {
        return Err(ApiError::bad_request("支付宝通知验签失败"));
    }
    let app_id = params.get("app_id").map(|s| s.as_str()).unwrap_or("");
    if app_id != state.config.alipay_app_id.trim() {
        return Err(ApiError::bad_request("app_id 不匹配"));
    }
    let trade_status = params.get("trade_status").map(|s| s.as_str()).unwrap_or("");
    if trade_status != "TRADE_SUCCESS" && trade_status != "TRADE_FINISHED" {
        // WAIT_BUYER_PAY 等非成功状态直接确认收到，不结算
        return Ok(());
    }
    let out_trade_no = params
        .get("out_trade_no")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let order = load_order_by_no(&state.pool, &out_trade_no).await?;
    let total_amount = params.get("total_amount").map(|s| s.as_str()).unwrap_or("");
    let paid_cents = yuan_to_cents(total_amount)
        .ok_or_else(|| ApiError::bad_request("通知金额格式无效"))?;
    if paid_cents != order.amount_cents {
        return Err(ApiError::bad_request(format!(
            "通知金额不一致：订单 {} 分，通知 {} 分",
            order.amount_cents, paid_cents
        )));
    }
    let trade_no = params.get("trade_no").map(|s| s.as_str()).unwrap_or("");
    settle_order(
        &state.pool,
        &order.order_no,
        trade_no,
        &[CHANNEL_ALIPAY],
    )
    .await?;
    Ok(())
}

/// 易支付异步通知（GET/POST 参数）：验签 -> 校验 pid / 金额 / 状态 -> 幂等结算。
pub async fn handle_epay_notify(
    state: &AppState,
    pairs: Vec<(String, String)>,
) -> Result<(), ApiError> {
    if !state.config.epay_configured() {
        return Err(ApiError::bad_request("易支付渠道未配置"));
    }
    let params = params_map(pairs);
    if !epay_verify(&params, &state.config.epay_key) {
        return Err(ApiError::bad_request("易支付通知验签失败"));
    }
    let pid = params.get("pid").map(|s| s.as_str()).unwrap_or("");
    if pid != state.config.epay_pid.trim() {
        return Err(ApiError::bad_request("pid 不匹配"));
    }
    let trade_status = params.get("trade_status").map(|s| s.as_str()).unwrap_or("");
    if trade_status != "TRADE_SUCCESS" {
        return Ok(());
    }
    let out_trade_no = params
        .get("out_trade_no")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let order = load_order_by_no(&state.pool, &out_trade_no).await?;
    let money = params.get("money").map(|s| s.as_str()).unwrap_or("");
    let paid_cents =
        yuan_to_cents(money).ok_or_else(|| ApiError::bad_request("通知金额格式无效"))?;
    if paid_cents != order.amount_cents {
        return Err(ApiError::bad_request(format!(
            "通知金额不一致：订单 {} 分，通知 {} 分",
            order.amount_cents, paid_cents
        )));
    }
    let trade_no = params.get("trade_no").map(|s| s.as_str()).unwrap_or("");
    settle_order(&state.pool, &order.order_no, trade_no, &[CHANNEL_EPAY]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_formatting_and_parsing() {
        assert_eq!(yuan(0), "0.00");
        assert_eq!(yuan(5), "0.05");
        assert_eq!(yuan(1500), "15.00");
        assert_eq!(yuan(123456), "1234.56");
        assert_eq!(yuan_to_cents("15.00"), Some(1500));
        assert_eq!(yuan_to_cents("15"), Some(1500));
        assert_eq!(yuan_to_cents("15.5"), Some(1550));
        assert_eq!(yuan_to_cents("0.01"), Some(1));
        assert_eq!(yuan_to_cents("15.00 "), Some(1500));
        assert_eq!(yuan_to_cents(""), None);
        assert_eq!(yuan_to_cents("abc"), None);
        assert_eq!(yuan_to_cents("1.2.3"), None);
        assert_eq!(yuan_to_cents("-5.00"), None);
        // 往返：分 -> 元 -> 分
        for c in [1i64, 99, 100, 1500, 99999] {
            assert_eq!(yuan_to_cents(&yuan(c)), Some(c));
        }
    }

    #[test]
    fn order_no_shape() {
        let no = new_order_no();
        assert!(no.starts_with("UP"));
        assert_eq!(no.len(), 22);
        assert!(no.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(no, new_order_no());
    }

    #[test]
    fn epay_sign_rules() {
        let mut params = BTreeMap::new();
        params.insert("pid".to_string(), "1001".to_string());
        params.insert("type".to_string(), "alipay".to_string());
        params.insert("out_trade_no".to_string(), "UP20260101000000123456".to_string());
        params.insert("name".to_string(), "月卡".to_string());
        params.insert("money".to_string(), "15.00".to_string());
        params.insert("empty".to_string(), String::new());
        params.insert("sign".to_string(), "ignored".to_string());
        params.insert("sign_type".to_string(), "MD5".to_string());
        let content = epay_sign_content(&params);
        assert_eq!(
            content,
            "money=15.00&name=月卡&out_trade_no=UP20260101000000123456&pid=1001&type=alipay"
        );
        let sign = epay_sign(&params, "secret-key");
        assert_eq!(sign.len(), 32);
        assert!(sign.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        params.insert("sign".to_string(), sign.clone());
        assert!(epay_verify(&params, "secret-key"));
        assert!(!epay_verify(&params, "wrong-key"));
        params.insert("money".to_string(), "0.01".to_string());
        assert!(!epay_verify(&params, "secret-key"));
        params.remove("sign");
        assert!(!epay_verify(&params, "secret-key"));
    }

    #[test]
    fn alipay_sign_content_rules() {
        let mut params = BTreeMap::new();
        params.insert("app_id".into(), "2021000000000000".into());
        params.insert("method".into(), "alipay.trade.precreate".into());
        params.insert("sign_type".into(), "RSA2".into());
        params.insert("biz_content".into(), "{\"out_trade_no\":\"UP1\"}".into());
        params.insert("sign".into(), "SIG".into());
        params.insert("notify_url".into(), String::new());
        // 请求签名：sign 除外，sign_type 参与，空值除外
        assert_eq!(
            alipay_sign_content(&params, &[]),
            "app_id=2021000000000000&biz_content={\"out_trade_no\":\"UP1\"}&method=alipay.trade.precreate&sign_type=RSA2"
        );
        // 通知验签：sign 与 sign_type 都排除
        let extra = {
            let mut p = params.clone();
            p.insert("trade_status".into(), "TRADE_SUCCESS".into());
            p
        };
        let notify_content = alipay_sign_content(&extra, &["sign_type"]);
        assert!(notify_content.contains("trade_status=TRADE_SUCCESS"));
        assert!(!notify_content.contains("sign_type"));
        assert!(!notify_content.contains("sign="));
    }

    #[test]
    fn rsa2_sign_and_verify_roundtrip() {
        use rsa::pkcs1::EncodeRsaPrivateKey;
        use rsa::pkcs8::EncodePublicKey;
        use rsa::pkcs8::LineEnding;
        use rsa::RsaPrivateKey;
        use rand::rngs::OsRng;

        let mut rng = OsRng;
        let private = RsaPrivateKey::new(&mut rng, 1024).expect("generate rsa key");
        let private_pem = private.to_pkcs1_pem(LineEnding::LF).unwrap().to_string();
        let public_pem = private
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();

        let content = "app_id=2021000000000000&biz_content={\"out_trade_no\":\"UP1\"}&method=alipay.trade.query&sign_type=RSA2";
        let sig = alipay_sign(&private_pem, content).unwrap();
        assert!(alipay_verify(&public_pem, content, &sig).unwrap());
        assert!(!alipay_verify(&public_pem, &format!("{content}x"), &sig).unwrap());
        assert!(alipay_verify(&public_pem, content, "not-base64!!").is_err());
        assert!(alipay_sign("bad pem", content).is_err());
        assert!(alipay_verify("bad pem", content, &sig).is_err());

        // 异步通知验签：sign/sign_type 不参与待签名串
        let mut params = BTreeMap::new();
        params.insert("app_id".into(), "2021000000000000".into());
        params.insert("out_trade_no".into(), "UP1".into());
        params.insert("trade_status".into(), "TRADE_SUCCESS".into());
        params.insert("total_amount".into(), "15.00".into());
        params.insert("sign_type".into(), "RSA2".into());
        let notify_content = alipay_sign_content(&params, &["sign_type"]);
        let notify_sig = alipay_sign(&private_pem, &notify_content).unwrap();
        params.insert("sign".into(), notify_sig);
        assert!(alipay_verify_notify(&public_pem, &params).unwrap());
        params.insert("total_amount".into(), "0.01".into());
        assert!(!alipay_verify_notify(&public_pem, &params).unwrap());
        params.remove("sign");
        assert!(!alipay_verify_notify(&public_pem, &params).unwrap());
    }

    #[test]
    fn qr_svg_renders() {
        let svg = qr_svg("https://qr.alipay.com/bax00000000000000000").unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
        assert!(qr_svg("").is_err());
    }

    #[test]
    fn package_input_validation() {
        let ok = VipPackageInput {
            name: "月卡".into(),
            days: 30,
            price_cents: 1500,
            description: "30 天".into(),
            enabled: true,
            sort: 10,
        };
        assert!(ok.clone().trimmed().validate().is_ok());
        let mut bad = ok.clone();
        bad.days = 0;
        assert!(bad.validate().is_err());
        let mut bad = ok.clone();
        bad.price_cents = 0;
        assert!(bad.validate().is_err());
        let mut bad = ok.clone();
        bad.name = "  ".into();
        assert!(bad.trimmed().validate().is_err());

        let t = TopupPackageInput {
            label: "充值 10 元".into(),
            amount_cents: 1000,
            bonus_cents: 0,
            enabled: true,
            sort: 10,
        };
        assert!(t.clone().trimmed().validate().is_ok());
        let mut bad = t.clone();
        bad.amount_cents = 0;
        assert!(bad.validate().is_err());
        let mut bad = t;
        bad.bonus_cents = -1;
        assert!(bad.validate().is_err());
    }
}
