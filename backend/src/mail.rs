use lettre::{
    message::{header::ContentType, Mailbox},
    transport::smtp::authentication::Credentials,
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};

use crate::error::ApiError;

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub from: String,
    /// tls（隐式 TLS，常见 465）| starttls（常见 587）| none（明文，仅本地测试）
    pub tls: String,
}

fn parse_mailbox(input: &str, label: &str) -> Result<Mailbox, ApiError> {
    input
        .trim()
        .parse::<Mailbox>()
        .map_err(|e| ApiError::bad_request(format!("{label}邮箱地址格式不正确：{e}")))
}

/// 生成重置密码邮件正文（与 build_reset_email 分开，便于单元测试直接校验）
pub fn reset_email_body(username: &str, token: &str, base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    format!(
        "{username}，你好：\n\n\
         我们收到了你在「用户管理面板」的密码重置申请。请在 30 分钟内完成重置：\n\n\
         1. 打开面板：{base}\n\
         2. 进入「登录 → 忘记密码」\n\
         3. 粘贴下面的重置令牌，并设置新密码：\n\n\
         {token}\n\n\
         重置令牌仅可使用一次；重置成功后，你所有已登录的会话都会失效。\n\
         如果这不是你本人的操作，请忽略本邮件，你的密码不会发生变化。\n"
    )
}

pub fn build_reset_email(
    smtp: &SmtpConfig,
    to: &str,
    username: &str,
    token: &str,
    base_url: &str,
) -> Result<Message, ApiError> {
    let from = parse_mailbox(&smtp.from, "发件人")?;
    let to = parse_mailbox(to, "收件人")?;
    let body = reset_email_body(username, token, base_url);
    Message::builder()
        .from(from)
        .to(to)
        .subject("【用户管理面板】重置密码")
        .header(ContentType::TEXT_PLAIN)
        .body(body)
        .map_err(|e| ApiError::internal(format!("构造重置密码邮件失败：{e}")))
}

pub async fn send_reset_email(
    smtp: &SmtpConfig,
    to: &str,
    username: &str,
    token: &str,
    base_url: &str,
) -> Result<(), ApiError> {
    if crate::auth::validate_email(to).is_err() {
        return Err(ApiError::bad_request("收件人邮箱格式不正确"));
    }
    let email = build_reset_email(smtp, to, username, token, base_url)?;
    let creds = Credentials::new(smtp.username.clone(), smtp.password.clone());
    let host = smtp.host.trim();
    let builder = match smtp.tls.as_str() {
        "none" => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host),
        "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)
            .map_err(|e| ApiError::internal(format!("初始化 SMTP(STARTTLS) 失败：{e}")))?,
        _ => AsyncSmtpTransport::<Tokio1Executor>::relay(host)
            .map_err(|e| ApiError::internal(format!("初始化 SMTP(TLS) 失败：{e}")))?,
    };
    let mailer = builder.port(smtp.port).credentials(creds).build();
    mailer
        .send(email)
        .await
        .map_err(|e| ApiError::BadGateway(format!("发送重置密码邮件失败：{e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> SmtpConfig {
        SmtpConfig {
            host: "smtp.example.com".into(),
            port: 465,
            username: "noreply@example.com".into(),
            password: "secret".into(),
            from: "用户管理面板 <noreply@example.com>".into(),
            tls: "tls".into(),
        }
    }

    #[test]
    fn builds_reset_email_with_token_and_link_text() {
        let body = reset_email_body("alice", "TOKEN_ABC123", "https://panel.example.com/");
        assert!(body.contains("TOKEN_ABC123"));
        assert!(body.contains("https://panel.example.com"));
        assert!(body.contains("alice"));
        assert!(!body.contains("https://panel.example.com//"));

        let msg = build_reset_email(
            &cfg(),
            "alice@example.com",
            "alice",
            "TOKEN_ABC123",
            "https://panel.example.com/",
        )
        .expect("构造重置邮件应当成功");
        let _ = msg;
    }

    #[test]
    fn rejects_invalid_addresses() {
        assert!(build_reset_email(&cfg(), "not-an-email", "alice", "t", "http://x").is_err());
        let mut bad = cfg();
        bad.from = "bad@@".into();
        assert!(build_reset_email(&bad, "alice@example.com", "alice", "t", "http://x").is_err());
    }
}
