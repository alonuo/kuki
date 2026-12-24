use axum::http::HeaderMap;
use sqlx::PgPool;

/// 客户端 IP：优先使用服务端中间件注入的 `x-muvisle-client-ip`（真实 TCP 对端地址；
/// 仅在显式启用 TRUST_PROXY_HEADERS 时才采信 X-Forwarded-For）；没有该头时才回退到代理头。
pub fn client_ip(headers: &HeaderMap) -> String {
    if let Some(value) = headers
        .get("x-muvisle-client-ip")
        .and_then(|v| v.to_str().ok())
    {
        let value = value.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn injected_client_ip_wins_over_forwarded_for() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", HeaderValue::from_static("1.2.3.4"));
        h.insert("x-muvisle-client-ip", HeaderValue::from_static("10.0.0.9"));
        assert_eq!(client_ip(&h), "10.0.0.9");
        let mut h2 = HeaderMap::new();
        h2.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.2.3.4, 5.6.7.8"),
        );
        assert_eq!(client_ip(&h2), "1.2.3.4");
        assert_eq!(client_ip(&HeaderMap::new()), "unknown");
    }
}
