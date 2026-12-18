//! 网易云音乐 `eapi` 协议加解密与本地二维码矢量渲染。
//!
//! 对齐 `MFC-Creations/NeteaseCloudMusicApi/util/crypto.js` 中的 `eapi` 算法：
//! - 密钥：`e82ckenh8dichen8`（AES-128-ECB + PKCS7 填充）
//! - 摘要：`md5("nobody{api_path}use{body_json}md5forencrypt")`
//! - 明文：`"{api_path}-36cd479b6b5-{body_json}-36cd479b6b5-{digest}"`
//! - 输出：大写十六进制字符串
//!
//! 复用了项目已有的 `aes`、`md-5`、`hex`、`base64` 依赖，无需引入额外加密库。

use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
use aes::Aes128;
use base64::Engine as _;
use md5::{Digest, Md5};
use qrcode::render::svg;
use qrcode::{EcLevel, QrCode};

const EAPI_KEY: &[u8; 16] = b"e82ckenh8dichen8";
const EAPI_DELIMITER: &str = "-36cd479b6b5-";

/// 计算小写 MD5 十六进制摘要
pub fn md5_hex(input: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

/// AES-128-ECB + PKCS7 填充加密（大写十六进制）
pub fn aes_128_ecb_encrypt_hex(plaintext: &[u8], key: &[u8; 16]) -> String {
    let cipher = Aes128::new(GenericArray::from_slice(key));
    let pad_len = 16 - (plaintext.len() % 16);
    let mut buf = Vec::with_capacity(plaintext.len() + pad_len);
    buf.extend_from_slice(plaintext);
    buf.resize(plaintext.len() + pad_len, pad_len as u8);

    for chunk in buf.chunks_exact_mut(16) {
        cipher.encrypt_block(GenericArray::from_mut_slice(chunk));
    }
    hex::encode_upper(buf)
}

/// 构造网易云 `eapi` 表单中的 `params` 参数值
pub fn eapi_encrypt(api_path: &str, body_json: &str) -> String {
    let message = format!("nobody{}use{}md5forencrypt", api_path, body_json);
    let digest = md5_hex(&message);
    let payload = format!(
        "{}{}{}{}{}",
        api_path, EAPI_DELIMITER, body_json, EAPI_DELIMITER, digest
    );
    aes_128_ecb_encrypt_hex(payload.as_bytes(), EAPI_KEY)
}

/// 将扫码登录 URL 渲染为高清晰矢量 SVG Data URL（供 `<img src>` 直接展示）
pub fn render_qr_svg_data_url(content: &str) -> Result<String, String> {
    let code = QrCode::with_error_correction_level(content.as_bytes(), EcLevel::M)
        .map_err(|e| format!("生成二维码失败: {}", e))?;
    let svg_xml = code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .quiet_zone(true)
        .dark_color(svg::Color("#11131a"))
        .light_color(svg::Color("#ffffff"))
        .build();
    let encoded = base64::engine::general_purpose::STANDARD.encode(svg_xml.as_bytes());
    Ok(format!("data:image/svg+xml;base64,{}", encoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eapi_encrypt_is_deterministic_upper_hex_aligned_blocks() {
        let out = eapi_encrypt("/api/login/qrcode/unikey", r#"{"type":3}"#);
        assert!(!out.is_empty());
        // 每个 AES 块 16 字节 = 32 个十六进制字符
        assert_eq!(out.len() % 32, 0);
        assert!(out.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase()));
        // 相同输入输出完全一致
        assert_eq!(out, eapi_encrypt("/api/login/qrcode/unikey", r#"{"type":3}"#));
    }

    #[test]
    fn qr_svg_data_url_is_valid_svg() {
        let url = "https://music.163.com/login?codekey=7828b93e-cedf-45b0-b794-6e8cf88cdf4a";
        let data_url = render_qr_svg_data_url(url).unwrap();
        assert!(data_url.starts_with("data:image/svg+xml;base64,"));
        let raw = base64::engine::general_purpose::STANDARD
            .decode(data_url.strip_prefix("data:image/svg+xml;base64,").unwrap())
            .unwrap();
        let text = String::from_utf8(raw).unwrap();
        assert!(text.contains("<svg"));
        assert!(text.contains("</svg>"));
    }
}
