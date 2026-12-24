mod archive;
mod audit;
mod auth;
mod cloud;
mod cloud_driver;
mod cloud_transfer;
mod config;
mod crypto_m115;
mod db_admin;
mod error;
mod http;
mod jellyfin;
mod mail;
mod models;
mod pay;
mod player;
mod playback;
mod routes;
mod settings;
mod strm;
mod strm_rules;
mod tmdb;

use std::sync::Arc;

use axum::{
    middleware,
    response::IntoResponse,
    routing::get,
    Router,
};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use crate::config::Config;

#[derive(Clone)]
pub struct AppState {
    pub pool: sqlx::PgPool,
    pub config: Arc<std::sync::RwLock<Config>>,
}

impl AppState {
    pub fn cfg(&self) -> Config {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn replace_config(&self, cfg: Config) {
        *self.config.write().unwrap_or_else(|e| e.into_inner()) = cfg;
    }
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

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        None | Some("serve") => serve().await,
        Some("backup") => cli_backup(args.get(1)).await,
        Some("restore") => cli_restore(args.get(1)).await,
        Some("help") | Some("--help") | Some("-h") => {
            print_cli_help();
            Ok(())
        }
        Some(other) => {
            eprintln!("未知命令：{other}");
            print_cli_help();
            std::process::exit(2);
        }
    }
}

fn print_cli_help() {
    println!(
        "kuki\n\n\
         用法：\n  \
           kuki [serve]               启动面板服务（默认）\n  \
           kuki backup <文件.json>     导出整库 JSON 备份到文件\n  \
           kuki restore <文件>         从 JSON 备份或 SQL 文件恢复数据（自动识别格式）\n  \
           kuki help                  显示本帮助\n\n\
         数据库连接：优先使用 DATABASE_URL；未设置时按 PGHOST / PGPORT / PGUSER / PGPASSWORD / PGDATABASE\n\
         自动对接本机 PostgreSQL（默认 127.0.0.1:5432、用户 postgres、库 kuki；库不存在时自动创建）。"
    );
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = Config::from_env()?;

    if config.ck_secret == cloud::DEV_FALLBACK_SECRET {
        tracing::warn!(
            "CK_ENCRYPTION_KEY 未设置，正在使用开发用默认密钥加密网盘 CK；生产环境请务必配置独立密钥"
        );
    }
    tracing::info!(
        env = %config.app_env,
        port = config.port,
        frontend_dist = %config.frontend_dist,
        database = %config::mask_database_url(&config.database_url),
        db_source = %config.db_source,
        "starting kuki backend"
    );

    let pool = connect_pool(&config).await?;

    sqlx::migrate!("./migrations").run(&pool).await?;
    seed_admin(&pool, &config).await?;

    // 管理员专属面板设置（数据库）覆盖 .env：首次启动或修改后即时生效
    let stored_settings = crate::settings::load(&pool).await?;
    crate::settings::apply(&mut config, &stored_settings);

    let state = AppState {
        pool,
        config: Arc::new(std::sync::RwLock::new(config)),
    };

    // 后台 STRM 定时/实时监测调度（每 20 秒检查一次任务）
    let scheduler_state = state.clone();
    tokio::spawn(async move {
        crate::strm::scheduler_loop(scheduler_state).await;
    });

    // 后台维护任务：定期清理过期会话与重置令牌，避免表无限增长
    let maintenance_state = state.clone();
    tokio::spawn(async move {
        maintenance_loop(maintenance_state).await;
    });

    let api = routes::api_router().layer(middleware::from_fn(routes::csrf_guard));
    let jellyfin_api = routes::jellyfin::router();

    let dist = std::path::PathBuf::from(&state.cfg().frontend_dist);
    let mut app = Router::new()
        .nest("/api", api)
        .merge(jellyfin_api);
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

    let app = app
        .layer(middleware::from_fn_with_state(
            state.clone(),
            routes::client_ip_guard,
        ))
        .layer(middleware::from_fn(routes::jellyfin::fallback_guard))
        .layer(TraceLayer::new_for_http())
        .with_state(state.clone());

    let addr = std::net::SocketAddr::from(([0, 0, 0, 0], state.cfg().port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("listening on http://{addr}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

// ============================ 数据库连接（自动对接本机 PostgreSQL） ============================

/// 建立连接池。若目标数据库不存在（SQLSTATE 3D000），会自动连接到维护库（postgres / template1）
/// 执行 `CREATE DATABASE`，随后重试连接——因此本机已有的 PostgreSQL 无需手动建库即可直接对接。
async fn connect_pool(config: &Config) -> Result<sqlx::PgPool, Box<dyn std::error::Error>> {
    let opts = config
        .database_url
        .parse::<PgConnectOptions>()?
        .application_name("kuki");
    match PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(std::time::Duration::from_secs(10))
        .connect_with(opts.clone())
        .await
    {
        Ok(pool) => Ok(pool),
        Err(err) if is_missing_database(&err) => {
            let db_name = opts.get_database().unwrap_or("kuki").to_string();
            if !config::can_auto_create_database(&db_name) {
                return Err(format!(
                    "数据库 '{db_name}' 不存在，且该名称属于保留库名，不会自动创建（也不会改动服务器上任何已有数据库）；请手动创建该库，或在「数据库管理 → 连接设置」/ 环境变量中改用其他库名"
                )
                .into());
            }
            tracing::warn!(
                "数据库 '{db_name}' 不存在，将仅新建该库并执行面板自身迁移（不会修改或删除服务器上任何已有数据库）…"
            );
            create_database(&opts, &db_name).await?;
            let pool = PgPoolOptions::new()
                .max_connections(10)
                .acquire_timeout(std::time::Duration::from_secs(10))
                .connect_with(opts)
                .await?;
            tracing::info!("数据库 '{db_name}' 已自动创建并连接");
            Ok(pool)
        }
        Err(err) => Err(Box::new(err)),
    }
}

fn is_missing_database(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("3D000"))
}

fn is_duplicate_database(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("42P04"))
}

async fn create_database(
    opts: &PgConnectOptions,
    db_name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let ident = db_admin::quote_ident(db_name).map_err(|e| e.user_message().to_string())?;
    let mut last_err: Option<sqlx::Error> = None;
    for maintenance in ["postgres", "template1"] {
        let admin_opts = opts
            .clone()
            .database(maintenance)
            .application_name("kuki");
        match PgPoolOptions::new()
            .max_connections(1)
            .connect_with(admin_opts)
            .await
        {
            Ok(admin_pool) => {
                let res = sqlx::query(&format!("CREATE DATABASE {ident}"))
                    .execute(&admin_pool)
                    .await;
                let _ = admin_pool.close().await;
                match res {
                    Ok(_) => return Ok(()),
                    // 并发启动时另一个实例已创建：视为成功
                    Err(e) if is_duplicate_database(&e) => return Ok(()),
                    Err(e) => {
                        return Err(format!(
                            "自动创建数据库 '{db_name}' 失败：{e}（请手动创建数据库后重试：CREATE DATABASE \"{db_name}\";）"
                        )
                        .into());
                    }
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    let detail = last_err
        .map(|e| e.to_string())
        .unwrap_or_else(|| "未知错误".to_string());
    Err(format!(
        "目标数据库 '{db_name}' 不存在，且无法连接维护库（postgres / template1）自动创建：{detail}"
    )
    .into())
}

// ============================ 命令行：备份 / 恢复 ============================

/// `kuki backup <文件.json>`：导出整库 JSON 备份（与面板「下载完整备份」格式相同）。
async fn cli_backup(file: Option<&String>) -> Result<(), Box<dyn std::error::Error>> {
    let Some(path) = file else {
        eprintln!("用法：kuki backup <输出文件.json>");
        std::process::exit(2);
    };
    let config = Config::from_env()?;
    tracing::info!(
        database = %config::mask_database_url(&config.database_url),
        "连接数据库并导出备份"
    );
    let pool = connect_pool(&config).await?;
    let backup = db_admin::create_backup(&pool)
        .await
        .map_err(|e| e.user_message().to_string())?;
    let tables = backup.tables.len();
    let rows: usize = backup.tables.iter().map(|t| t.rows.len()).sum();
    let json = serde_json::to_string_pretty(&backup)?;
    std::fs::write(path, json).map_err(|e| format!("写入备份文件失败（{path}）：{e}"))?;
    println!("备份完成：{tables} 张表、{rows} 行 → {path}");
    Ok(())
}

/// `kuki restore <文件>`：自动识别 JSON 备份（面板导出）或 SQL 文件并恢复数据。
async fn cli_restore(file: Option<&String>) -> Result<(), Box<dyn std::error::Error>> {
    let Some(path) = file else {
        eprintln!("用法：kuki restore <备份文件.json | 导出文件.sql>");
        std::process::exit(2);
    };
    let content =
        std::fs::read_to_string(path).map_err(|e| format!("读取备份文件失败（{path}）：{e}"))?;
    let config = Config::from_env()?;
    tracing::info!(
        database = %config::mask_database_url(&config.database_url),
        "连接数据库并执行恢复"
    );
    let pool = connect_pool(&config).await?;
    // 恢复前先把表结构迁移到最新版本（空库恢复时也能自动建表）
    sqlx::migrate!("./migrations").run(&pool).await?;
    // 恢复前自动备份当前整库（与面板恢复一致），默认保存到 DATA_DIR/db_backups。
    let pre_backup = db_admin::create_backup(&pool)
        .await
        .map_err(|e| e.user_message().to_string())?;
    let data_dir = std::path::Path::new(&config.db_config_file)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let pre_path = db_admin::write_backup_file(&data_dir.join("db_backups"), "pre-restore", &pre_backup)
        .map_err(|e| e.user_message().to_string())?;
    println!("恢复前自动备份：{}", pre_path.display());
    let outcome = db_admin::restore_with_format(&pool, &content, None)
        .await
        .map_err(|e| e.user_message().to_string())?;
    println!("恢复完成（{}）：{}", outcome.format, outcome.message);
    Ok(())
}

async fn no_frontend() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "kuki API 正在运行，但前端尚未构建。请在 frontend/ 目录执行 `trunk build`，并确保 FRONTEND_DIST 指向 frontend/dist。",
    )
}

/// 首次启动时初始化管理员账号：
/// - 已存在：确保拥有 admin 角色（不修改已有密码）；
/// - 不存在且提供了 ADMIN_PASSWORD：按该密码创建；
/// - 不存在且未提供 ADMIN_PASSWORD：生成随机密码创建，并在启动日志中打印一次（登录后请立即修改）。
/// 未设置 ADMIN_USERNAME 时默认用户名 `admin`。
async fn seed_admin(
    pool: &sqlx::PgPool,
    config: &Config,
) -> Result<(), Box<dyn std::error::Error>> {
    let username = config
        .admin_username
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("admin");

    let admin_role: (i64,) = sqlx::query_as("SELECT id FROM roles WHERE name = 'admin'")
        .fetch_one(pool)
        .await?;

    let existing: Option<(i64,)> = sqlx::query_as("SELECT id FROM users WHERE username = $1")
        .bind(username)
        .fetch_optional(pool)
        .await?;

    let (admin_holders,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE r.name = 'admin'",
    )
    .fetch_one(pool)
    .await?;

    if let Some((user_id,)) = existing {
        // 只有当前完全没有 admin 角色用户时才补授权，避免管理员改名/删号后他人注册同名账号重启提权
        if admin_holders == 0 {
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            )
            .bind(user_id)
            .bind(admin_role.0)
            .execute(pool)
            .await?;
            tracing::warn!("系统中没有任何管理员，已为现有用户 '{username}' 补授权 admin 角色");
        } else {
            tracing::info!(
                "admin user '{username}' already exists; admin role already held by {admin_holders} account(s), leaving roles unchanged"
            );
        }
        return Ok(());
    }

    let provided = config.admin_password.as_deref().filter(|s| !s.is_empty());
    let generated = provided.is_none();
    let password = match provided {
        Some(p) => p.to_string(),
        None => random_admin_password(),
    };

    auth::validate_password(&password).map_err(|e| {
        format!("ADMIN_PASSWORD 不符合密码策略（需 8-128 位且包含字母和数字）: {e:?}")
    })?;
    let hash = auth::hash_password(&password).map_err(|e| format!("{e:?}"))?;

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

    if generated {
        tracing::warn!(
            "已创建初始管理员 '{username}'（邮箱 {}），随机密码：{password} —— 请登录后立即在「个人中心」修改；也可在 .env 设置 ADMIN_PASSWORD（仅在首次创建时生效）",
            config.admin_email
        );
    } else {
        tracing::info!("seeded admin user '{username}' <{}>", config.admin_email);
    }
    Ok(())
}

/// 生成 16 位随机初始密码（12 字母 + 4 数字，满足「8-128 位且含字母和数字」策略）。
fn random_admin_password() -> String {
    const LETTERS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz";
    const DIGITS: &[u8] = b"23456789";
    let mut out = String::with_capacity(16);
    for _ in 0..12 {
        out.push(LETTERS[(rand::random::<u32>() as usize) % LETTERS.len()] as char);
    }
    for _ in 0..4 {
        out.push(DIGITS[(rand::random::<u32>() as usize) % DIGITS.len()] as char);
    }
    out
}

// 保留 `get` 引用避免未使用导入告警（axum 路由构建在 routes 模块内）。
#[allow(dead_code)]
fn _keep_get_import() -> axum::routing::MethodRouter<AppState> {
    get(|| async { "ok" })
}

/// 后台维护循环：启动时立即执行一次，之后每小时清理过期会话与过期/已用的重置令牌。
async fn maintenance_loop(state: AppState) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        if let Err(e) = cleanup_expired(&state.pool).await {
            tracing::warn!("清理过期会话/重置令牌失败：{e}");
        }
    }
}

async fn cleanup_expired(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    let sessions = sqlx::query("DELETE FROM sessions WHERE expires_at < now()")
        .execute(pool)
        .await?;
    let tokens = sqlx::query(
        "DELETE FROM password_reset_tokens \
         WHERE expires_at < now() - interval '1 day' \
            OR (used_at IS NOT NULL AND used_at < now() - interval '1 day')",
    )
    .execute(pool)
    .await?;
    let jellyfin_sessions = sqlx::query("DELETE FROM jellyfin_sessions WHERE expires_at < now()")
        .execute(pool)
        .await?;
    let expired_sessions = sessions.rows_affected() + jellyfin_sessions.rows_affected();
    let expired_reset_tokens = tokens.rows_affected();
    if expired_sessions + expired_reset_tokens > 0 {
        tracing::info!(
            expired_sessions,
            expired_reset_tokens,
            "已清理过期会话/重置令牌"
        );
    }
    Ok(())
}
