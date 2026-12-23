//! 115 网盘 proapi 的 m115 加解密（下载直链接口 `proapi.115.com/app/chrome/downurl` 使用）。
//!
//! 算法与开源实现保持一致（elevengo 的 `internal/crypto/m115`、115driver 的 `pkg/crypto/m115`）：
//! 客户端用内置 RSA 公钥（N, e=65537）对「16 字节随机 key + 明文」做分段 RSA 变换后 base64，
//! 服务端返回的 `data` 用同一公钥做一次幂运算还原。
//! 仅使用 num-bigint 做模幂，不引入额外加密库。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use num_bigint::BigUint;
use rand::RngCore;

pub type Key = [u8; 16];

const MODULUS_HEX: &str = "8686980c0f5a24c4b9d43020cd2c22703ff3f450756529058b1cf88f09b86021\
36477198a6e2683149659bd122c33592fdb5ad47944ad1ea4d36c6b172aad633\
8c3bb6ac6227502d010993ac967d1aef00f0c8e038de2e4d3bc2ec368af2e9f1\
0a6f1eda4f7262f136420c07c331b871bf139f74f3010e3c4fe57df3afb71683";

const KEY_LEN: usize = 128;

const XOR_CLIENT_KEY: [u8; 12] = [
    0x78, 0x06, 0xad, 0x4c, 0x33, 0x86, 0x5d, 0x18, 0x4c, 0x01, 0x3f, 0x46,
];

const XOR_KEY_SEED: [u8; 144] = [
    0xf0, 0xe5, 0x69, 0xae, 0xbf, 0xdc, 0xbf, 0x8a, 0x1a, 0x45, 0xe8, 0xbe, 0x7d, 0xa6, 0x73, 0xb8,
    0xde, 0x8f, 0xe7, 0xc4, 0x45, 0xda, 0x86, 0xc4, 0x9b, 0x64, 0x8b, 0x14, 0x6a, 0xb4, 0xf1, 0xaa,
    0x38, 0x01, 0x35, 0x9e, 0x26, 0x69, 0x2c, 0x86, 0x00, 0x6b, 0x4f, 0xa5, 0x36, 0x34, 0x62, 0xa6,
    0x2a, 0x96, 0x68, 0x18, 0xf2, 0x4a, 0xfd, 0xbd, 0x6b, 0x97, 0x8f, 0x4d, 0x8f, 0x89, 0x13, 0xb7,
    0x6c, 0x8e, 0x93, 0xed, 0x0e, 0x0d, 0x48, 0x3e, 0xd7, 0x2f, 0x88, 0xd8, 0xfe, 0xfe, 0x7e, 0x86,
    0x50, 0x95, 0x4f, 0xd1, 0xeb, 0x83, 0x26, 0x34, 0xdb, 0x66, 0x7b, 0x9c, 0x7e, 0x9d, 0x7a, 0x81,
    0x32, 0xea, 0xb6, 0x33, 0xde, 0x3a, 0xa9, 0x59, 0x34, 0x66, 0x3b, 0xaa, 0xba, 0x81, 0x60, 0x48,
    0xb9, 0xd5, 0x81, 0x9c, 0xf8, 0x6c, 0x84, 0x77, 0xff, 0x54, 0x78, 0x26, 0x5f, 0xbe, 0xe8, 0x1e,
    0x36, 0x9f, 0x34, 0x80, 0x5c, 0x45, 0x2c, 0x9b, 0x76, 0xd5, 0x1b, 0x8f, 0xcc, 0xc3, 0xb8, 0xf5,
];

/// 生成 16 字节随机 key。
pub fn generate_key() -> Key {
    let mut key = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut key);
    key
}

fn modulus() -> BigUint {
    BigUint::parse_bytes(MODULUS_HEX.as_bytes(), 16).expect("内置 RSA 模数应为合法十六进制")
}

fn exponent() -> BigUint {
    BigUint::from(65537u32)
}

fn xor_derive_key(seed: &[u8], size: usize) -> Vec<u8> {
    let mut key = vec![0u8; size];
    for i in 0..size {
        key[i] = seed[i].wrapping_add(XOR_KEY_SEED[size * i]);
        key[i] ^= XOR_KEY_SEED[size * (size - i - 1)];
    }
    key
}

fn xor_transform(data: &mut [u8], key: &[u8]) {
    let data_size = data.len();
    if data_size == 0 || key.is_empty() {
        return;
    }
    let key_size = key.len();
    let m = data_size % 4;
    for i in 0..m {
        data[i] ^= key[i % key_size];
    }
    for i in m..data_size {
        data[i] ^= key[(i - m) % key_size];
    }
}

fn rsa_transform(input: &[u8]) -> Vec<u8> {
    let n = modulus();
    let e = exponent();
    let mut out = Vec::with_capacity(input.len() + KEY_LEN);
    let mut offset = 0;
    while offset < input.len() {
        let end = (offset + KEY_LEN).min(input.len());
        let m = BigUint::from_bytes_be(&input[offset..end]);
        let c = m.modpow(&e, &n);
        let bytes = c.to_bytes_be();
        if bytes.len() < KEY_LEN {
            out.extend(std::iter::repeat(0u8).take(KEY_LEN - bytes.len()));
        }
        out.extend_from_slice(&bytes);
        offset += KEY_LEN;
    }
    out
}

fn rsa_encrypt(input: &[u8]) -> Vec<u8> {
    let n = modulus();
    let e = exponent();
    let mut rng = rand::thread_rng();
    let mut out = Vec::with_capacity(input.len() + KEY_LEN);
    let mut offset = 0;
    while offset < input.len() {
        let slice_len = (KEY_LEN - 11).min(input.len() - offset);
        let pad_len = KEY_LEN - slice_len - 3;
        let mut block = vec![0u8; KEY_LEN];
        block[0] = 0;
        block[1] = 2;
        for i in 0..pad_len {
            let b = (rng.next_u32() % 255) as u8;
            block[2 + i] = b + 1;
        }
        block[pad_len + 2] = 0;
        block[pad_len + 3..].copy_from_slice(&input[offset..offset + slice_len]);
        let m = BigUint::from_bytes_be(&block);
        let c = m.modpow(&e, &n);
        let bytes = c.to_bytes_be();
        if bytes.len() < KEY_LEN {
            out.extend(std::iter::repeat(0u8).take(KEY_LEN - bytes.len()));
        }
        out.extend_from_slice(&bytes);
        offset += slice_len;
    }
    out
}

fn rsa_decrypt_into(input: &[u8], out: &mut Vec<u8>) {
    let n = modulus();
    let e = exponent();
    let mut offset = 0;
    while offset < input.len() {
        let end = (offset + KEY_LEN).min(input.len());
        let m = BigUint::from_bytes_be(&input[offset..end]);
        let c = m.modpow(&e, &n);
        let bytes = c.to_bytes_be();
        // 去掉 0x00 0x02 填充前缀：取第一个非首位 0 字节之后的全部内容
        if let Some(pos) = bytes
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, b)| **b == 0)
            .map(|(i, _)| i)
        {
            out.extend_from_slice(&bytes[pos + 1..]);
        }
        offset += KEY_LEN;
    }
}

/// 加密请求体：`base64(RSA(key || input))`。
pub fn encode(input: &[u8], key: &Key) -> String {
    let mut buf = Vec::with_capacity(16 + input.len());
    buf.extend_from_slice(key);
    buf.extend_from_slice(input);
    {
        let data = &mut buf[16..];
        let k4 = xor_derive_key(&key[..], 4);
        xor_transform(data, &k4);
        data.reverse();
        xor_transform(data, &XOR_CLIENT_KEY);
    }
    B64.encode(rsa_encrypt(&buf))
}

/// 解密响应体（与服务端共用同一公钥做逆运算）。
pub fn decode(input: &str, key: &Key) -> Result<Vec<u8>, String> {
    let raw = B64
        .decode(input.trim())
        .map_err(|e| format!("m115 响应不是合法 base64：{e}"))?;
    if raw.len() < KEY_LEN {
        return Err("m115 响应长度不足".to_string());
    }
    let mut plain = Vec::with_capacity(raw.len());
    rsa_decrypt_into(&raw, &mut plain);
    if plain.len() < 16 {
        return Err("m115 响应解密后长度不足".to_string());
    }
    let prefix: Vec<u8> = plain[..16].to_vec();
    let mut out = plain[16..].to_vec();
    let k12 = xor_derive_key(&prefix, 12);
    xor_transform(&mut out, &k12);
    out.reverse();
    let k4 = xor_derive_key(&key[..], 4);
    xor_transform(&mut out, &k4);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_key_is_deterministic() {
        let key = [7u8; 16];
        assert_eq!(xor_derive_key(&key, 4), xor_derive_key(&key, 4));
        assert_eq!(xor_derive_key(&key, 4).len(), 4);
        assert_eq!(xor_derive_key(&key, 12).len(), 12);
    }

    #[test]
    fn xor_transform_is_self_inverse() {
        let k4 = xor_derive_key(&[9u8; 16], 4);
        let mut data = b"hello world".to_vec();
        let orig = data.clone();
        xor_transform(&mut data, &k4);
        assert_ne!(data, orig);
        xor_transform(&mut data, &k4);
        assert_eq!(data, orig);

        let mut small = vec![1u8, 2, 3, 4, 5, 6, 7];
        let orig_small = small.clone();
        xor_transform(&mut small, &XOR_CLIENT_KEY);
        xor_transform(&mut small, &XOR_CLIENT_KEY);
        assert_eq!(small, orig_small);
    }

    #[test]
    fn encode_produces_rsa_block_sized_base64() {
        let key = generate_key();
        let encoded = encode(b"{\"pickcode\":\"abc\"}", &key);
        let decoded = B64.decode(&encoded).expect("base64");
        assert_eq!(decoded.len() % KEY_LEN, 0);
        assert!(decoded.len() >= KEY_LEN);
    }

    #[test]
    fn decode_rejects_garbage() {
        let key = generate_key();
        assert!(decode("!!!not-base64!!!", &key).is_err());
        assert!(decode("AAAA", &key).is_err());
    }
}
