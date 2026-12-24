pub mod audit;
pub mod auth;
pub mod cloud;
pub mod media;
pub mod media_transfer;
pub mod roles;
pub mod users;
pub mod tmdb;
pub mod mounts;
pub mod strm;
pub mod pay;
pub mod db;
pub mod players;
pub mod play_api;
pub mod settings;
pub mod archive;

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Request, State},
    http::{HeaderValue, Method},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde_json::json;
use std::net::SocketAddr;

use crate::{error::ApiError, AppState};

pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/me", get(auth::me))
        .route("/auth/change-password", post(auth::change_password))
        .route("/auth/forgot-password", post(auth::forgot_password))
        .route("/auth/reset-password", post(auth::reset_password))
        .route("/users", get(users::list_users).post(users::create_user))
        .route(
            "/users/{id}",
            get(users::get_user)
                .patch(users::update_user)
                .delete(users::delete_user),
        )
        .route("/users/{id}/roles", put(users::set_roles))
        .route("/roles", get(roles::list_roles).post(roles::create_role))
        .route(
            "/roles/{id}",
            put(roles::update_role).delete(roles::delete_role),
        )
        .route("/permissions", get(roles::list_permissions))
        .route(
            "/settings",
            get(settings::get_settings).put(settings::update_settings),
        )
        .route("/audit", get(audit::list_audit))
        .route("/me/cloud", get(cloud::list_cloud_accounts))
        .route(
            "/me/cloud/{provider}",
            put(cloud::bind_cloud_cookie).delete(cloud::unbind_cloud_cookie),
        )
        .route("/media", get(media::list_media).post(media::create_media))
        .route(
            "/media/{id}",
            put(media::update_media).delete(media::delete_media),
        )
        .route("/media/{id}/fetch", post(media::fetch_media))
        .route("/tmdb/search", get(tmdb::search_tmdb))
        .route("/media/{id}/receive", post(media::receive_media))
        .route("/media/{id}/watched", post(media::mark_watched))
        .route("/media/{id}/cleanup", post(media::cleanup_media))
        .route("/media/{id}/transfer", post(media_transfer::transfer_media))
        .route("/media/{id}/play", post(media_transfer::play_media))
        .route("/strm/jobs", get(strm::list_jobs).post(strm::create_job))
        .route(
            "/strm/jobs/{id}",
            put(strm::update_job).delete(strm::delete_job),
        )
        .route("/strm/jobs/{id}/run", post(strm::run_job))
        .route("/pay/catalog", get(pay::catalog))
        .route("/pay/orders", get(pay::list_my_orders).post(pay::create_order))
        .route("/pay/orders/{order_no}", get(pay::get_order))
        .route("/pay/orders/{order_no}/mock-pay", post(pay::mock_pay))
        .route(
            "/pay/notify/alipay",
            get(pay::notify_alipay_get).post(pay::notify_alipay_post),
        )
        .route(
            "/pay/notify/epay",
            get(pay::notify_epay_get).post(pay::notify_epay_post),
        )
        .route(
            "/pay/vip-packages",
            get(pay::list_vip_packages_admin).post(pay::create_vip_package),
        )
        .route(
            "/pay/vip-packages/{id}",
            put(pay::update_vip_package).delete(pay::delete_vip_package),
        )
        .route(
            "/pay/topup-packages",
            get(pay::list_topup_packages_admin).post(pay::create_topup_package),
        )
        .route(
            "/pay/topup-packages/{id}",
            put(pay::update_topup_package).delete(pay::delete_topup_package),
        )
        .route("/pay/admin/orders", get(pay::admin_orders))
        .route(
            "/strm/settings",
            get(strm::get_settings).put(strm::update_settings),
        )
        .route(
            "/strm/rules",
            get(strm::list_rules).post(strm::create_rule),
        )
        .route(
            "/strm/rules/{id}",
            put(strm::update_rule).delete(strm::delete_rule),
        )
        .route("/db/overview", get(db::overview))
        .route("/db/tables", get(db::tables))
        .route("/db/tables/{schema}/{table}/structure", get(db::table_structure))
        .route("/db/tables/{schema}/{table}/rows", get(db::table_rows))
        .route("/db/tables/{schema}/{table}/export", get(db::table_export))
        .route("/db/sessions", get(db::sessions))
        .route("/db/sessions/{pid}/terminate", post(db::terminate_session))
        .route("/db/maintenance", post(db::maintenance))
        .route("/db/query", post(db::run_query))
        .route("/db/backup", get(db::backup))
        .route(
            "/db/restore",
            post(db::restore).layer(DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/players", get(players::list_players))
        .route("/players/{provider}", put(players::update_player))
        .route("/players/emby/test", post(players::emby_test))
        .route("/players/emby/refresh", post(players::emby_refresh))
        .route("/players/emby/libraries", get(players::emby_libraries))
        .route("/players/emby/sessions", get(players::emby_sessions))
        .route("/play/links", post(players::create_play_link))
        .route("/play/{token}", get(players::public_play))
        .route("/play/strm", get(play_api::list_strm_play))
        .route("/play/key/rotate", post(play_api::rotate_play_key))
        .route("/play/records", get(play_api::list_play_records))
        .route(
            "/play/u/{play_key}/strm/{strm_file_id}",
            get(play_api::public_strm_play),
        )
        .route(
            "/play/strm/{strm_file_id}/watched",
            post(play_api::strm_watched),
        )
        .route(
            "/play/strm/{strm_file_id}/cleanup",
            post(play_api::strm_cleanup),
        )
        .route("/strm/jobs/{id}/prewarm", post(play_api::prewarm_strm_job))
        .route("/mounts", get(mounts::list_mounts).post(mounts::create_mount))
        .route("/db/connection", get(db::get_connection))
        .route("/db/connection/test", post(db::test_connection))
        .route("/db/connection/save", post(db::save_connection))
        .route("/db/connection/clear", post(db::clear_connection))
        .route(
            "/mounts/{id}",
            put(mounts::update_mount).delete(mounts::delete_mount),
        )
        .route("/mounts/{id}/ls", get(mounts::ls_mount))
        .route(
            "/archive/jobs",
            get(archive::list_jobs).post(archive::create_job),
        )
        .route(
            "/archive/jobs/{id}",
            put(archive::update_job).delete(archive::delete_job),
        )
        .route("/archive/jobs/{id}/preview", post(archive::preview_job))
        .route("/archive/jobs/{id}/run", post(archive::run_job))
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

/// 轻量 CSRF 防护：所有写操作必须带自定义请求头 `x-requested-with: kuki`。
/// 跨站表单/简单请求无法伪造自定义头，配合 SameSite=Strict 会话 Cookie 使用。
pub async fn csrf_guard(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    // 支付异步通知来自支付宝 / 易支付服务器（不会带自定义头），靠签名验签保护，豁免 CSRF 头校验
    let path = req.uri().path().to_string();
    if path.starts_with("/api/pay/notify/") || path.starts_with("/pay/notify/") {
        return next.run(req).await;
    }
    if matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        let ok = req
            .headers()
            .get("x-requested-with")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.eq_ignore_ascii_case("kuki"))
            .unwrap_or(false);
        if !ok {
            return ApiError::forbidden("缺少 CSRF 保护头（x-requested-with）").into_response();
        }
    }
    next.run(req).await
}

/// 记录真实客户端 IP：默认使用 TCP 对端地址（ConnectInfo）；只有显式启用 TRUST_PROXY_HEADERS
/// （开发/测试默认启用）时才采信 X-Forwarded-For。结果写入内部头 `x-kuki-client-ip`，
/// 客户端伪造的同名头会被覆盖，避免通过伪造 IP 绕过登录限流或污染审计日志。
pub async fn client_ip_guard(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let forwarded = if state.cfg().trust_proxy_headers {
        req.headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').next())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().to_string())
        .filter(|s| !s.is_empty());
    match forwarded.or(peer) {
        Some(ip) => {
            if let Ok(value) = HeaderValue::from_str(&ip) {
                req.headers_mut().insert("x-kuki-client-ip", value);
            }
        }
        None => {
            req.headers_mut().remove("x-kuki-client-ip");
        }
    }
    next.run(req).await
}
