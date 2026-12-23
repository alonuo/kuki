use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Form, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{audit, auth, error::ApiError, pay, AppState};

// ============================ 用户端 ============================

pub async fn catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    let vips = pay::list_vip_packages(&state.pool, true).await?;
    let tops = pay::list_topup_packages(&state.pool, true).await?;
    let (balance_cents, vip_expires_at) = pay::user_wallet(&state.pool, actor.id).await?;
    Ok(Json(json!({
        "vip_packages": vips,
        "topup_packages": tops,
        "balance_cents": balance_cents,
        "vip_expires_at": vip_expires_at,
        "channels": {
            "alipay_f2f": state.config.alipay_configured(),
            "epay": state.config.epay_configured(),
            "balance": true,
            "mock": state.config.pay_mock,
        }
    })))
}

#[derive(Deserialize)]
pub struct CreateOrderReq {
    kind: String,
    package_id: i64,
    channel: String,
}

pub async fn create_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateOrderReq>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    let created = pay::create_order(
        &state,
        actor.id,
        &actor.username,
        body.kind.trim(),
        body.package_id,
        body.channel.trim(),
    )
    .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "pay.order_request",
        "pay",
        &created.order.order_no,
        &format!(
            "发起支付：{}，渠道 {}，结果 {}",
            created.order.package_name, created.order.channel, created.pay_type
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "order": created.order,
        "pay_type": created.pay_type,
        "qr_svg": created.qr_svg,
        "pay_url": created.pay_url
    })))
}

pub async fn list_my_orders(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<pay::PayOrder>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    Ok(Json(pay::list_user_orders(&state.pool, actor.id, 50).await?))
}

pub async fn get_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_no): Path<String>,
) -> Result<Json<pay::PayOrder>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    let order = pay::load_order_by_no(&state.pool, &order_no).await?;
    if order.user_id != actor.id && actor.require("pay:manage").is_err() {
        return Err(ApiError::forbidden("无权查看该订单"));
    }
    let order = pay::refresh_order(&state, order).await?;
    Ok(Json(order))
}

pub async fn mock_pay(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(order_no): Path<String>,
) -> Result<Json<pay::PayOrder>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    if !state.config.pay_mock {
        return Err(ApiError::bad_request(
            "演示支付未启用（PAY_MOCK=true 仅用于开发/测试）",
        ));
    }
    let order = pay::load_order_by_no(&state.pool, &order_no).await?;
    if order.user_id != actor.id {
        return Err(ApiError::forbidden("无权操作该订单"));
    }
    if order.channel != pay::CHANNEL_MOCK {
        return Err(ApiError::bad_request("该订单不是演示支付订单"));
    }
    let trade_no = format!("MOCK{}", chrono::Utc::now().timestamp_millis());
    let paid = pay::settle_order(
        &state.pool,
        &order_no,
        &trade_no,
        &[pay::CHANNEL_MOCK],
    )
    .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "pay.mock_pay",
        "pay",
        &paid.order_no,
        &format!("演示渠道完成订单：{}，金额 {} 元", paid.package_name, pay::yuan(paid.amount_cents)),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(paid))
}

// ============================ 异步通知（无需 CSRF 头，靠验签保护） ============================

fn notify_response(ok: bool) -> Response {
    let body = if ok { "success" } else { "failure" };
    (
        StatusCode::OK,
        [("content-type", "text/plain; charset=utf-8")],
        body,
    )
        .into_response()
}

fn pairs_from_map(map: HashMap<String, String>) -> Vec<(String, String)> {
    map.into_iter().collect()
}

pub async fn notify_alipay_post(
    State(state): State<AppState>,
    Form(params): Form<HashMap<String, String>>,
) -> Response {
    match pay::handle_alipay_notify(&state, pairs_from_map(params)).await {
        Ok(()) => notify_response(true),
        Err(e) => {
            tracing::warn!("支付宝通知处理失败：{}", e.user_message());
            notify_response(false)
        }
    }
}

pub async fn notify_alipay_get(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    match pay::handle_alipay_notify(&state, pairs_from_map(params)).await {
        Ok(()) => notify_response(true),
        Err(e) => {
            tracing::warn!("支付宝通知处理失败：{}", e.user_message());
            notify_response(false)
        }
    }
}

pub async fn notify_epay_post(
    State(state): State<AppState>,
    Form(params): Form<HashMap<String, String>>,
) -> Response {
    match pay::handle_epay_notify(&state, pairs_from_map(params)).await {
        Ok(()) => notify_response(true),
        Err(e) => {
            tracing::warn!("易支付通知处理失败：{}", e.user_message());
            notify_response(false)
        }
    }
}

pub async fn notify_epay_get(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    match pay::handle_epay_notify(&state, pairs_from_map(params)).await {
        Ok(()) => notify_response(true),
        Err(e) => {
            tracing::warn!("易支付通知处理失败：{}", e.user_message());
            notify_response(false)
        }
    }
}

// ============================ 管理端（pay:manage） ============================

#[derive(Deserialize)]
pub struct VipPackageReq {
    name: String,
    days: i32,
    price_cents: i64,
    #[serde(default)]
    description: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_sort")]
    sort: i32,
}

#[derive(Deserialize)]
pub struct TopupPackageReq {
    label: String,
    amount_cents: i64,
    #[serde(default)]
    bonus_cents: i64,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_sort")]
    sort: i32,
}

fn default_true() -> bool {
    true
}

fn default_sort() -> i32 {
    100
}

impl VipPackageReq {
    fn into_input(self) -> pay::VipPackageInput {
        pay::VipPackageInput {
            name: self.name,
            days: self.days,
            price_cents: self.price_cents,
            description: self.description,
            enabled: self.enabled,
            sort: self.sort,
        }
        .trimmed()
    }
}

impl TopupPackageReq {
    fn into_input(self) -> pay::TopupPackageInput {
        pay::TopupPackageInput {
            label: self.label,
            amount_cents: self.amount_cents,
            bonus_cents: self.bonus_cents,
            enabled: self.enabled,
            sort: self.sort,
        }
        .trimmed()
    }
}

pub async fn list_vip_packages_admin(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<pay::VipPackage>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    Ok(Json(pay::list_vip_packages(&state.pool, false).await?))
}

pub async fn create_vip_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<VipPackageReq>,
) -> Result<Json<pay::VipPackage>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    let input = body.into_input();
    input.validate()?;
    let sql = format!(
        "INSERT INTO vip_packages (name, days, price_cents, description, enabled, sort) VALUES ($1,$2,$3,$4,$5,$6) RETURNING {}",
        "id, name, days, price_cents, description, enabled, sort"
    );
    let pkg: pay::VipPackage = sqlx::query_as(&sql)
        .bind(&input.name)
        .bind(input.days)
        .bind(input.price_cents)
        .bind(&input.description)
        .bind(input.enabled)
        .bind(input.sort)
        .fetch_one(&state.pool)
        .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "pay.vip_package_create",
        "pay",
        &pkg.id.to_string(),
        &format!(
            "创建 VIP 套餐「{}」：{} 天，{} 元，{}",
            pkg.name,
            pkg.days,
            pay::yuan(pkg.price_cents),
            if pkg.enabled { "启用" } else { "停用" }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(pkg))
}

pub async fn update_vip_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<VipPackageReq>,
) -> Result<Json<pay::VipPackage>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    let _ = pay::load_vip_package(&state.pool, id).await?;
    let input = body.into_input();
    input.validate()?;
    let pkg: pay::VipPackage = sqlx::query_as(
        "UPDATE vip_packages SET name=$1, days=$2, price_cents=$3, description=$4, enabled=$5, sort=$6, updated_at=now() WHERE id=$7 RETURNING id, name, days, price_cents, description, enabled, sort",
    )
    .bind(&input.name)
    .bind(input.days)
    .bind(input.price_cents)
    .bind(&input.description)
    .bind(input.enabled)
    .bind(input.sort)
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "pay.vip_package_update",
        "pay",
        &pkg.id.to_string(),
        &format!(
            "更新 VIP 套餐「{}」：{} 天，{} 元，{}",
            pkg.name,
            pkg.days,
            pay::yuan(pkg.price_cents),
            if pkg.enabled { "启用" } else { "停用" }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(pkg))
}

pub async fn delete_vip_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    let pkg = pay::load_vip_package(&state.pool, id).await?;
    sqlx::query("DELETE FROM vip_packages WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "pay.vip_package_delete",
        "pay",
        &id.to_string(),
        &format!("删除 VIP 套餐「{}」", pkg.name),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_topup_packages_admin(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<pay::TopupPackage>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    Ok(Json(pay::list_topup_packages(&state.pool, false).await?))
}

pub async fn create_topup_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<TopupPackageReq>,
) -> Result<Json<pay::TopupPackage>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    let input = body.into_input();
    input.validate()?;
    let pkg: pay::TopupPackage = sqlx::query_as(
        "INSERT INTO topup_packages (label, amount_cents, bonus_cents, enabled, sort) VALUES ($1,$2,$3,$4,$5) RETURNING id, label, amount_cents, bonus_cents, enabled, sort",
    )
    .bind(&input.label)
    .bind(input.amount_cents)
    .bind(input.bonus_cents)
    .bind(input.enabled)
    .bind(input.sort)
    .fetch_one(&state.pool)
    .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "pay.topup_package_create",
        "pay",
        &pkg.id.to_string(),
        &format!(
            "创建充值档位「{}」：{} 元，赠送 {} 元，{}",
            pkg.label,
            pay::yuan(pkg.amount_cents),
            pay::yuan(pkg.bonus_cents),
            if pkg.enabled { "启用" } else { "停用" }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(pkg))
}

pub async fn update_topup_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<TopupPackageReq>,
) -> Result<Json<pay::TopupPackage>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    let _ = pay::load_topup_package(&state.pool, id).await?;
    let input = body.into_input();
    input.validate()?;
    let pkg: pay::TopupPackage = sqlx::query_as(
        "UPDATE topup_packages SET label=$1, amount_cents=$2, bonus_cents=$3, enabled=$4, sort=$5, updated_at=now() WHERE id=$6 RETURNING id, label, amount_cents, bonus_cents, enabled, sort",
    )
    .bind(&input.label)
    .bind(input.amount_cents)
    .bind(input.bonus_cents)
    .bind(input.enabled)
    .bind(input.sort)
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "pay.topup_package_update",
        "pay",
        &pkg.id.to_string(),
        &format!(
            "更新充值档位「{}」：{} 元，赠送 {} 元，{}",
            pkg.label,
            pay::yuan(pkg.amount_cents),
            pay::yuan(pkg.bonus_cents),
            if pkg.enabled { "启用" } else { "停用" }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(pkg))
}

pub async fn delete_topup_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    let pkg = pay::load_topup_package(&state.pool, id).await?;
    sqlx::query("DELETE FROM topup_packages WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "pay.topup_package_delete",
        "pay",
        &id.to_string(),
        &format!("删除充值档位「{}」", pkg.label),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct AdminOrdersQuery {
    page: Option<i64>,
    limit: Option<i64>,
    status: Option<String>,
}

pub async fn admin_orders(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<AdminOrdersQuery>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("pay:manage")?;
    let page = q.page.unwrap_or(1).max(1);
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    let status = q.status.as_deref().map(|s| s.trim()).filter(|s| !s.is_empty());
    if let Some(st) = status {
        if !matches!(st, "pending" | "paid" | "closed") {
            return Err(ApiError::bad_request("status 仅支持 pending / paid / closed"));
        }
    }
    let (items, total) = pay::list_admin_orders(&state.pool, status, page, limit).await?;
    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "limit": limit
    })))
}
