//! 共享 HTTP 客户端：复用连接池与 TLS 会话，避免每次外部请求都新建 `reqwest::Client`。
//! 按超时时间分组缓存（连接池与超时绑定），构建失败时记录告警并返回错误由调用方处理。

use std::sync::OnceLock;
use std::time::Duration;

use reqwest::Client;

fn build(timeout_secs: u64) -> Option<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_secs))
        .pool_idle_timeout(Duration::from_secs(90))
        .user_agent(concat!("muvisle/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| {
            tracing::warn!("初始化共享 HTTP 客户端失败（timeout={timeout_secs}s）：{e}");
        })
        .ok()
}

fn cached(
    cell: &'static OnceLock<Option<Client>>,
    timeout_secs: u64,
) -> Result<&'static Client, String> {
    cell.get_or_init(|| build(timeout_secs))
        .as_ref()
        .ok_or_else(|| "初始化 HTTP 客户端失败".to_string())
}

/// 按超时时间获取共享客户端（10 / 12 / 15 / 20 秒，其他值使用 20 秒）。
pub fn client(timeout_secs: u64) -> Result<&'static Client, String> {
    static C10: OnceLock<Option<Client>> = OnceLock::new();
    static C12: OnceLock<Option<Client>> = OnceLock::new();
    static C15: OnceLock<Option<Client>> = OnceLock::new();
    static C20: OnceLock<Option<Client>> = OnceLock::new();
    match timeout_secs {
        10 => cached(&C10, 10),
        12 => cached(&C12, 12),
        15 => cached(&C15, 15),
        _ => cached(&C20, 20),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_client_is_reused() {
        let a = client(20).expect("build shared client");
        let b = client(20).expect("reuse shared client");
        assert!(std::ptr::eq(a, b));
        // 其他未单独配置的超时也复用 20 秒客户端
        let c = client(99).expect("fallback shared client");
        assert!(std::ptr::eq(a, c));
    }
}
