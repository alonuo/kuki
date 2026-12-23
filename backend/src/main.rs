mod audit;
mod cloud;
mod cloud_driver;
mod cloud_transfer;
mod crypto_m115;
mod tmdb;
mod mail;
mod auth;
mod config;
mod error;
mod models;
mod routes;
mod strm;
mod strm_rules;
mod pay;

use std::sync::Arc;

use axum::{
    middleware,
    response::IntoResponse,
    routing::get,
    Router,
};
use sqlx::postgres::PgPoolOptions;
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use crate::config::Config;

#[derive(Clone)]
pub struct AppState {
    pub pool: sqlx::PgPool,
    pub config: Arc<Config>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,tower_http=info".into()),
        )
        .init();

    let config = Config::from_env()?;

    if config.ck_secret == cloud::DEV_FALLBACK_SECRET {
        tracing::warn!(
            "CK_ENCRYPTION_KEY 未设置，正在使用开发用默认密钥加密网盘 CK；生产环境请务必配置独立密钥"
        );
    }
    tracing::info!(
        env = %config.app_env,
        port = config.port,
        frontend_dist = %config.frontend_dist,
        "starting user-panel backend"
    );

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&config.database_url)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;
    seed_admin(&pool, &config).await?;

    let state = AppState {
        pool,
        config: Arc::new(config),
    };

    // 后台 STRM 定时/实时监测调度（每 20 秒检查一次任务）
    let scheduler_state = state.clone();
    tokio::spawn(async move {
        crate::strm::scheduler_loop(scheduler_state).await;
    });

    let api = routes::api_router().layer(middleware::from_fn(routes::csrf_guard));

    let dist = std::path::PathBuf::from(&state.config.frontend_dist);
    let mut app = Router::new().nest("/api", api);
    if dist.join("index.html").exists() {
        let serve = ServeDir::new(&dist).fallback(ServeFile::new(dist.join("index.html")));
        app = app.fallback_service(serve);
        tracing::info!("serving frontend from {}", dist.display());
    } else {
        app = app.fallback(no_frontend);
        tracing::warn!(
            "frontend dist not found at {} (run `trunk build` in frontend/ and set FRONTEND_DIST); serving API only",
            dist.display()
        );
    }

    let app = app.layer(TraceLayer::new_for_http()).with_state(state.clone());

    let addr = std::net::SocketAddr::from(([0, 0, 0, 0], state.config.port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn no_frontend() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "user-panel API 正在运行，但前端尚未构建。请在 frontend/ 目录执行 `trunk build`，并确保 FRONTEND_DIST 指向 frontend/dist。",
    )
}

/// 首次启动时按环境变量初始化管理员账号；已存在则只确保其拥有 admin 角色。
async fn seed_admin(
    pool: &sqlx::PgPool,
    config: &Config,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(username) = config.admin_username.as_deref() else {
        return Ok(());
    };
    let Some(password) = config.admin_password.as_deref() else {
        tracing::warn!("已设置 ADMIN_USERNAME 但未设置 ADMIN_PASSWORD，跳过管理员初始化");
        return Ok(());
    };

    let admin_role: (i64,) = sqlx::query_as("SELECT id FROM roles WHERE name = 'admin'")
        .fetch_one(pool)
        .await?;

    let existing: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE username = $1")
        .bind(username)
        .fetch_optional(pool)
        .await?;

    if let Some((user_id,)) = existing {
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(user_id)
            .bind(admin_role.0)
            .execute(pool)
            .await?;
        tracing::info!("admin user '{username}' already exists; ensured admin role");
        return Ok(());
    }

    auth::validate_password(password)
        .map_err(|e| format!("ADMIN_PASSWORD 不符合密码策略（需 8-128 位且包含字母和数字）: {e:?}"))?;
    let hash = auth::hash_password(password).map_err(|e| format!("{e:?}"))?;

    let mut tx = pool.begin().await?;
    let (user_id,): (i64,) = sqlx::query_as(
        "INSERT INTO users (username, email, password_hash) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(username)
    .bind(&config.admin_email)
    .bind(&hash)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(user_id)
        .bind(admin_role.0)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    tracing::info!("seeded admin user '{username}' <{}>", config.admin_email);
    Ok(())
}

// 保留 `get` 引用避免未使用导入告警（axum 路由构建在 routes 模块内）。
#[allow(dead_code)]
fn _keep_get_import() -> axum::routing::MethodRouter<AppState> {
    get(|| async { "ok" })
}
