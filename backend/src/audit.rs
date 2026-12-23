use axum::http::HeaderMap;
use sqlx::PgPool;

/// 从代理头里尽力取客户端 IP；拿不到就记为 unknown。
pub fn client_ip(headers: &HeaderMap) -> String {
    if let Some(value) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = value.split(',').next() {
            let first = first.trim();
            if !first.is_empty() {
                return first.to_string();
            }
        }
    }
    if let Some(value) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
        let value = value.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    "unknown".to_string()
}

/// 写一条审计日志；写失败只记录告警，不影响主流程。
#[allow(clippy::too_many_arguments)]
pub async fn log(
    pool: &PgPool,
    actor_id: Option<i64>,
    actor_name: &str,
    action: &str,
    target_type: &str,
    target_id: &str,
    detail: &str,
    ip: &str,
) {
    let result = sqlx::query(
        "INSERT INTO audit_logs (actor_id, actor_name, action, target_type, target_id, detail, ip) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(actor_id)
    .bind(actor_name)
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(detail)
    .bind(ip)
    .execute(pool)
    .await;

    if let Err(err) = result {
        tracing::warn!("写入审计日志失败: {err}");
    }
}
