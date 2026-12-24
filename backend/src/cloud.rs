use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::error::ApiError;

/// 开发环境未配置 CK_ENCRYPTION_KEY 时使用的占位密钥；生产环境禁止使用。
pub const DEV_FALLBACK_SECRET: &str = "kuki-dev-insecure-cookie-key-change-me";

pub fn validate_provider(provider: &str) -> Result<&'static str, ApiError> {
    match provider {
        "115" => Ok("115"),
        "123" => Ok("123"),
        _ => Err(ApiError::bad_request(
            "不支持的网盘类型，仅支持 115 或 123",
        )),
    }
}

/// 派生加密密钥的域分隔前缀（v1）；兼容旧名 `muvisle` / `yunmu` / `user-panel` 时期的密文解密。
const CK_KEY_PREFIX: &[u8] = b"kuki-ck-key-v1:";
const CK_KEY_PREFIX_LEGACY_MUVISLE: &[u8] = b"muvisle-ck-key-v1:";
const CK_KEY_PREFIX_LEGACY_YUNMU: &[u8] = b"yunmu-ck-key-v1:";
const CK_KEY_PREFIX_LEGACY_USER_PANEL: &[u8] = b"user-panel-ck-key-v1:";

fn derive_key_with(prefix: &[u8], secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(prefix);
    hasher.update(secret.as_bytes());
    hasher.finalize().into()
}

fn derive_key(secret: &str) -> [u8; 32] {
    derive_key_with(CK_KEY_PREFIX, secret)
}

pub fn normalize_cookie(raw: &str) -> Result<String, ApiError> {
    let cookie = raw.trim().to_string();
    if !(8..=8192).contains(&cookie.len()) {
        return Err(ApiError::bad_request("Cookie 长度不合法（需为 8-8192 个字符）"));
    }
    if cookie.chars().any(|c| c == '\n' || c == '\r' || c == '\0') {
        return Err(ApiError::bad_request("Cookie 不能包含换行符或空字符"));
    }
    Ok(cookie)
}

pub fn parse_cookie_pairs(cookie: &str) -> Vec<(String, String)> {
    cookie
        .split(';')
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                return None;
            }
            let (key, value) = part.split_once('=')?;
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            Some((key.to_string(), value.trim().to_string()))
        })
        .collect()
}

/// 仅做格式/字段层面的本地校验；不访问第三方接口。
pub fn validate_cookie(provider: &str, cookie: &str) -> Result<(), ApiError> {
    let pairs = parse_cookie_pairs(cookie);
    if pairs.is_empty() {
        return Err(ApiError::bad_request(
            "Cookie 格式不正确，应为 key=value; key2=value2 形式",
        ));
    }
    if pairs.iter().any(|(_, value)| value.is_empty()) {
        return Err(ApiError::bad_request(
            "Cookie 中存在空值字段，请从浏览器复制完整的 Cookie",
        ));
    }
    match provider {
        "115" => {
            let keys: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
            let has_uid = keys.contains(&"UID");
            let has_cid_or_seid = keys.contains(&"CID") || keys.contains(&"SEID");
            if !has_uid || !has_cid_or_seid {
                return Err(ApiError::bad_request(
                    "115 网盘 Cookie 需包含 UID 以及 CID 或 SEID 字段",
                ));
            }
        }
        "123" => {
            // 123 云盘网页版 Cookie 字段随版本可能变化，这里只要求是合法键值对
            let keys: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
            let looks_like_token = keys.iter().any(|k| {
                let lower = k.to_ascii_lowercase();
                lower.contains("token") || lower.contains("passport")
            });
            if !looks_like_token {
                return Err(ApiError::bad_request(
                    "123 云盘 Cookie 需包含登录令牌字段（如 sso-token / authorToken / accessToken）",
                ));
            }
        }
        _ => return Err(ApiError::bad_request("不支持的网盘类型")),
    }
    Ok(())
}

/// 脱敏展示：仅保留前 6 位与后 4 位。
pub fn mask_cookie(cookie: &str) -> String {
    let chars: Vec<char> = cookie.chars().collect();
    let len = chars.len();
    if len <= 12 {
        return "****".to_string();
    }
    let head: String = chars[..6].iter().collect();
    let tail: String = chars[len - 4..].iter().collect();
    format!("{head}****{tail}")
}

/// 加密：随机 12 字节 nonce + AES-256-GCM 密文，整体 Base64。
pub fn encrypt_cookie(secret: &str, cookie: &str) -> Result<String, ApiError> {
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| ApiError::internal(format!("初始化加密器失败：{e}")))?;
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, cookie.as_bytes())
        .map_err(|e| ApiError::internal(format!("加密失败：{e}")))?;
    let mut out = Vec::with_capacity(12 + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(B64.encode(out))
}

pub fn decrypt_cookie(secret: &str, encoded: &str) -> Result<String, ApiError> {
    let data = B64
        .decode(encoded)
        .map_err(|_| ApiError::internal("Cookie 密文格式错误"))?;
    if data.len() < 12 + 16 {
        return Err(ApiError::internal("Cookie 密文长度不合法"));
    }
    let (nonce_bytes, ciphertext) = data.split_at(12);
    let nonce = Nonce::from_slice(nonce_bytes);
    // 依次尝试新前缀与旧名（muvisle / yunmu / user-panel）前缀派生的密钥：兼容升级前的 CK / Emby API Key 密文
    for key in [
        derive_key(secret),
        derive_key_with(CK_KEY_PREFIX_LEGACY_MUVISLE, secret),
        derive_key_with(CK_KEY_PREFIX_LEGACY_YUNMU, secret),
        derive_key_with(CK_KEY_PREFIX_LEGACY_USER_PANEL, secret),
    ] {
        if let Ok(cipher) = Aes256Gcm::new_from_slice(&key) {
            if let Ok(plaintext) = cipher.decrypt(nonce, ciphertext) {
                return String::from_utf8(plaintext)
                    .map_err(|_| ApiError::internal("Cookie 明文不是合法 UTF-8"));
            }
        }
    }
    Err(ApiError::internal(
        "Cookie 解密失败（加密密钥可能已更换，请让用户重新绑定）",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const COOKIE_115: &str = "UID=12345_A1; CID=abcdef123456; SEID=secret-seid-7890";

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let secret = "unit-test-secret";
        let encrypted = encrypt_cookie(secret, COOKIE_115).unwrap();
        assert!(!encrypted.contains("secret-seid"));
        assert_ne!(encrypted, COOKIE_115);
        let decrypted = decrypt_cookie(secret, &encrypted).unwrap();
        assert_eq!(decrypted, COOKIE_115);
        // 同一明文两次加密得到不同密文（随机 nonce）
        let encrypted2 = encrypt_cookie(secret, COOKIE_115).unwrap();
        assert_ne!(encrypted, encrypted2);
    }

    #[test]
    fn decrypt_with_wrong_secret_fails() {
        let encrypted = encrypt_cookie("secret-a", COOKIE_115).unwrap();
        assert!(decrypt_cookie("secret-b", &encrypted).is_err());
        assert!(decrypt_cookie("secret-a", "not-base64!!").is_err());
        assert!(decrypt_cookie("secret-a", "AAAA").is_err());
    }

    fn decrypt_accepts_legacy_prefixes() {
        use aes_gcm::aead::{Aead, KeyInit};
        use rand::RngCore;
        let secret = "unit-test-secret";
        for legacy in [
            CK_KEY_PREFIX_LEGACY_MUVISLE,
            CK_KEY_PREFIX_LEGACY_YUNMU,
            CK_KEY_PREFIX_LEGACY_USER_PANEL,
        ] {
            let key = derive_key_with(legacy, secret);
            let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
            let mut nonce_bytes = [0u8; 12];
            rand::thread_rng().fill_bytes(&mut nonce_bytes);
            let nonce = Nonce::from_slice(&nonce_bytes);
            let ct = cipher.encrypt(nonce, COOKIE_115.as_bytes()).unwrap();
            let mut out = Vec::with_capacity(12 + ct.len());
            out.extend_from_slice(&nonce_bytes);
            out.extend_from_slice(&ct);
            let encoded = B64.encode(out);
            // 旧名 muvisle / yunmu / user-panel 前缀加密的历史密文仍可被解密（升级兼容）
            assert_eq!(decrypt_cookie(secret, &encoded).unwrap(), COOKIE_115);
        }
    }

    #[test]
    fn mask_keeps_only_edges() {
        let masked = mask_cookie(COOKIE_115);
        assert!(masked.contains("****"));
        assert!(!masked.contains("secret-seid"));
        assert_eq!(masked.len(), 6 + 4 + 4);
        assert_eq!(mask_cookie("short"), "****");
    }

    #[test]
    fn provider_and_cookie_validation() {
        assert_eq!(validate_provider("115").unwrap(), "115");
        assert_eq!(validate_provider("123").unwrap(), "123");
        assert!(validate_provider("aliyun").is_err());

        assert!(normalize_cookie(COOKIE_115).is_ok());
        assert!(normalize_cookie("abc").is_err());
        assert!(normalize_cookie("UID=1; CID=2\nX=3").is_err());

        assert!(validate_cookie("115", COOKIE_115).is_ok());
        assert!(validate_cookie("115", "UID=1; CID=2; SEID=ok-value").is_ok());
        assert!(validate_cookie("115", "UID=1; SEID=ok-value").is_ok());
        assert!(validate_cookie("115", "CID=1; SEID=ok-value").is_err());
        assert!(validate_cookie("115", "not-a-cookie").is_err());
        assert!(validate_cookie("115", "UID=1; CID=").is_err());

        assert!(validate_cookie("123", "authorToken=abc123; accessToken=def456").is_ok());
        assert!(validate_cookie("123", "passport=abc123456").is_ok());
        assert!(validate_cookie("123", "sso-token=eyJhbGciOi.payload.sig").is_ok());
        assert!(validate_cookie("123", "foo=bar; baz=qux").is_err());
        assert!(validate_cookie("other", "a=b").is_err());
    }

    #[test]
    fn parse_pairs_handles_spaces_and_empty_parts() {
        let pairs = parse_cookie_pairs(" A=1 ; ;B = 2 ");
        assert_eq!(
            pairs,
            vec![("A".to_string(), "1".to_string()), ("B".to_string(), "2".to_string())]
        );
    }
}
