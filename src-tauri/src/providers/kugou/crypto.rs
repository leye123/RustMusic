//! 酷狗社区接口加解密工具。
//!
//! 算法与常量严格对齐 kugou_api Dart 包源码（见 docs/KUGOU Dart API 参考梳理.md）：
//! - AES-CBC + PKCS7，自动密钥为 MD5(tempKey)，IV 为 md5Key 后 16 字节
//! - RSA 原始加密（无填充），十六进制输出
//! - MD5 签名
//!
//! ⚠️ 合规提示：这些常量用于模拟酷狗 Android 客户端访问社区/逆向接口，
//! 非官方授权。本模块默认不被核心播放器调用，属 opt-in 能力。

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use md5::Digest;
use md5::Md5;

// kugou_api Dart 源码用 pointycastle 的 AESEngine，key = utf8.encode(md5(tempKey))。
// md5 结果是 32 个十六进制字符 → 32 字节 → 实际是 AES-256（不是 AES-128）。
// 这正是此前登录 params 无法被服务端解密的根因。
type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;

/// 标准版 RSA 公钥（Base64 DER），对齐 kStandardRsaPublicKey
pub const STANDARD_RSA_PUBLIC_KEY_B64: &str =
    "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDIAG7QOELSYoIJvTFJhMpe1s/gbjDJX51HBNnEl5HXqTW6lQ7LC8jr9fWZTwusknp+sVGzwd40MwP6U5yDE27M/X1+UR4tvOGOqp94TJtQ1EPnWGWXngpeIW5GxoQGao1rmYWAu6oi1z9XkChrsUdC6DJE5E221wf/4WLFxwAtRQIDAQAB";

/// 标准版签名盐值（kStandardSignatureSalt）
pub const STANDARD_SIGNATURE_SALT: &str = "OIlwieks28dk2k092lksi2UIkp";
pub const STANDARD_APPID: u32 = 1005;
pub const STANDARD_CLIENTVER: u32 = 20489;
/// 标准版密码登录 t3（kStandardLoginT3）
pub const STANDARD_LOGIN_T3: &str = "MCwwLDAsMCwwLDAsMCwwLDA=";
/// 标准版密码登录 t1（kStandardLoginT1）
pub const STANDARD_LOGIN_T1: &str = "562a6f12a6e803453647d16a08f5f0c2ff7eee692cba2ab74cc4c8ab47fc467561a7c6b586ce7dc46a63613b246737c03a1dc8f8d162d8ce1d2c71893d19f1d4b797685a4c6d3d81341cbde65e488c4829a9b4d42ef2df470eb102979fa5adcdd9b4eecfea8b909ff7599abeb49867640f10c3c70fc444effca9d15db44a9a6c907731e2bb0f22cd9b3536380169995693e5f0e2424e3378097d3813186e3fe96bbe7023808a0981b4e2b6135a76faac";
/// 标准版密码登录 t2（kStandardLoginT2）
pub const STANDARD_LOGIN_T2: &str = "31c4daf4cf480169ccea1cb7d4a209295865a9d2b788510301694db229b87807469ea0d41b4d4b9173c2151da7294aeebfc9738df154bbdf11a4e117bb5dff6a3af8ce5ce333e681c1f29a44038f27567d58992eb81283e080778ac77db1400fdf49b7cf7e26be2e5af4da7830cc3be4";
/// refreshToken 使用的 AES key/iv（对齐 Dart 源码）
pub const REFRESH_KEY: &str = "90b8382a1bb4ccdcf063102053fd75b8";
pub const REFRESH_IV: &str = "f063102053fd75b8";
/// Web 端签名盐值（kWebSignatureSalt），用于二维码接口
pub const WEB_SIGNATURE_SALT: &str = "NVPh5oo715z5DIWAeQlhMDsWXXQV4hwt";
/// 来源应用 ID（kSrcAppid），用于二维码接口
pub const SRC_APPID: u32 = 2919;

pub fn md5_hex(input: &str) -> String {
    let digest = Md5::digest(input.as_bytes());
    hex::encode(digest)
}

/// 生成 16 字节随机十六进制字符串（tempKey）
pub fn random_hex_16() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// 按 Dart cryptoAesEncrypt/cryptoAesDecrypt 的规则派生 AES 密钥与 IV：
/// - 显式提供 key+iv：直接按字面量 UTF-8 字节使用（refresh 场景，key 为 32 字节 → AES-256）
/// - 否则：key=md5(tempKey)（32 个 hex 字符 → 32 字节 → AES-256），iv=key 的后 16 字节
fn derive_key_iv(key: Option<&str>, iv: Option<&str>) -> (Vec<u8>, Vec<u8>, Option<String>) {
    match (key, iv) {
        (Some(k), Some(v)) => (k.as_bytes().to_vec(), v.as_bytes().to_vec(), None),
        _ => {
            let temp = key.map(|s| s.to_string()).unwrap_or_else(random_hex_16);
            let md5_key = md5_hex(&temp); // 32 位 hex，作为 32 字节 UTF-8 密钥（AES-256）
            (
                md5_key.as_bytes().to_vec(),
                md5_key[16..].as_bytes().to_vec(),
                Some(temp),
            )
        }
    }
}

/// AES-256-CBC 加密（PKCS7），返回 (密文 hex, tempKey)。
/// 对齐 Dart cryptoAesEncrypt：显式 key/iv 时 return_key 为 None。
pub fn aes_encrypt(input: &str, key: Option<&str>, iv: Option<&str>) -> (String, Option<String>) {
    let (key_bytes, iv_bytes, return_key) = derive_key_iv(key, iv);
    let cipher = Aes256CbcEnc::new_from_slices(&key_bytes, &iv_bytes)
        .expect("AES-256 key must be 32 bytes, iv must be 16 bytes");
    let mut buf = input.as_bytes().to_vec();
    let n = buf.len();
    buf.resize(n + 16, 0);
    let ct = cipher.encrypt_padded_mut::<Pkcs7>(&mut buf[..], n).expect("AES encrypt");
    (hex::encode(ct), return_key)
}

/// AES-256-CBC 解密。`key` 为 tempKey（未显式提供时内部会做 MD5 派生），
/// 若提供 iv 则 key 按字面量使用。返回 UTF-8 明文。
pub fn aes_decrypt_with_key(hex_cipher: &str, key: &str, iv: Option<&str>) -> Option<String> {
    let data = hex::decode(hex_cipher).ok()?;
    let (key_bytes, iv_bytes, _) = derive_key_iv(Some(key), iv);
    let cipher = Aes256CbcDec::new_from_slices(&key_bytes, &iv_bytes).ok()?;
    let mut buf = data;
    let len = buf.len();
    let pt = cipher.decrypt_padded_mut::<Pkcs7>(&mut buf[..len]).ok()?;
    String::from_utf8(pt.to_vec()).ok()
}

/// 兼容旧调用的显式 key/iv 解密（key/iv 按字面量）
pub fn aes_decrypt_hex(hex_cipher: &str, key: &str, iv: &str) -> Option<String> {
    aes_decrypt_with_key(hex_cipher, key, Some(iv))
}

// ===== 设备注册（r_register_dev）专用：AES-128-CBC + Base64 =====
// 与登录用 AES-256 不同：key = md5(tempKey) 的前 16 字符，iv = 后 16 字符。
type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

/// 6 位小写随机串（对齐参考实现的 randomString(6).toLowerCase()）
pub fn random_key6() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::thread_rng();
    (0..6)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect()
}

/// AES-128-CBC + PKCS7 加密，输出 Base64
pub fn aes_128_encrypt_b64(plain: &str, temp_key: &str) -> String {
    use base64::Engine;
    let md5 = md5_hex(temp_key);
    let key = &md5.as_bytes()[0..16];
    let iv = &md5.as_bytes()[16..32];
    let cipher = Aes128CbcEnc::new_from_slices(key, iv).expect("AES-128 key/iv 长度");
    let mut buf = plain.as_bytes().to_vec();
    let n = buf.len();
    buf.resize(n + 16, 0);
    let ct = cipher
        .encrypt_padded_mut::<Pkcs7>(&mut buf[..], n)
        .expect("AES-128 encrypt");
    base64::engine::general_purpose::STANDARD.encode(ct)
}

/// AES-128-CBC + PKCS7 解密（输入 Base64）
pub fn aes_128_decrypt_b64(cipher_b64: &str, temp_key: &str) -> Option<String> {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD
        .decode(cipher_b64.as_bytes())
        .ok()?;
    let md5 = md5_hex(temp_key);
    let key = &md5.as_bytes()[0..16];
    let iv = &md5.as_bytes()[16..32];
    let cipher = Aes128CbcDec::new_from_slices(key, iv).ok()?;
    let mut buf = data;
    let len = buf.len();
    let pt = cipher.decrypt_padded_mut::<Pkcs7>(&mut buf[..len]).ok()?;
    String::from_utf8(pt.to_vec()).ok()
}

/// 从 Base64 DER 公钥解析 (n, e, 密钥字节长度)
fn rsa_key_parts(public_key_b64: &str) -> Result<(num_bigint::BigInt, num_bigint::BigInt, usize), String> {
    use base64::Engine;
    let der = base64::engine::general_purpose::STANDARD
        .decode(public_key_b64)
        .map_err(|e| format!("RSA 公钥 base64 解码失败: {}", e))?;
    let mut ints = Vec::new();
    let mut i = 0usize;
    while i + 1 < der.len() {
        if der[i] == 0x02 {
            let len = der[i + 1] as usize;
            if i + 2 + len <= der.len() {
                let slice = &der[i + 2..i + 2 + len];
                let slice = if slice.first() == Some(&0) { &slice[1..] } else { slice };
                ints.push(num_bigint::BigInt::from_bytes_be(num_bigint::Sign::Plus, slice));
                i += 2 + len;
                continue;
            }
        }
        i += 1;
    }
    if ints.len() < 2 {
        return Err("RSA 公钥 DER 解析失败".into());
    }
    let n_idx = ints.len() - 2;
    let modulus = ints[n_idx].clone();
    let exponent = ints[n_idx + 1].clone();
    let key_len = modulus.to_bytes_be().1.len();
    Ok((modulus, exponent, key_len))
}

/// RSA PKCS#1 v1.5 加密（标准填充），对齐参考实现 rsaEncrypt2，输出小写十六进制。
/// 设备注册接口的 `p` 字段要求改用标准填充（与登录的原始加密不同）。
pub fn rsa_encrypt_pkcs1(data: &str, public_key_b64: &str) -> Result<String, String> {
    use rand::Rng;
    let (modulus, exponent, key_len) = rsa_key_parts(public_key_b64)?;
    let msg = data.as_bytes();
    if msg.len() + 11 > key_len {
        return Err("待加密数据超过 RSA 密钥长度".into());
    }
    let ps_len = key_len - 3 - msg.len();
    let mut em = Vec::with_capacity(key_len);
    em.push(0x00);
    em.push(0x02);
    let mut rng = rand::thread_rng();
    while em.len() < 2 + ps_len {
        let b: u8 = rng.gen_range(1..=255); // 非零填充字节
        em.push(b);
    }
    em.push(0x00);
    em.extend_from_slice(msg);
    let m = num_bigint::BigInt::from_bytes_be(num_bigint::Sign::Plus, &em);
    let c = m.modpow(&exponent, &modulus);
    let (_, bytes) = c.to_bytes_be();
    let mut hex = hex::encode(bytes);
    while hex.len() < key_len * 2 {
        hex.insert(0, '0');
    }
    Ok(hex)
}

/// 设备注册签名：md5("1014" + 排序后的参数值 + "1014")（对齐 signatureRegisterParams）
pub fn signature_register_params(params: &std::collections::BTreeMap<String, String>) -> String {
    let mut values: Vec<&str> = params.values().map(|v| v.as_str()).collect();
    values.sort();
    md5_hex(&format!("1014{}{}", values.join(""), "1014"))
}

/// 取播放地址接口的 key 参数（对齐参考实现 signKey，标准版盐值）。
/// md5(hash + salt + appid + mid + userid)
pub const SONG_URL_SIGN_SALT: &str = "57ae12eb6890223e355ccfcb74edf70d";

pub fn sign_key(hash: &str, mid: &str, userid: i64, appid: u32) -> String {
    md5_hex(&format!(
        "{}{}{}{}{}",
        hash, SONG_URL_SIGN_SALT, appid, mid, userid
    ))
}

/// 新版私有播放地址（/v6/priv_url）tracker_param.key 使用的盐值
pub const PRIV_URL_SIGN_SALT: &str = "185672dd44712f60bb1736df5a377e82";

pub fn sign_key_priv(hash: &str, mid: &str, userid: i64, appid: u32) -> String {
    md5_hex(&format!(
        "{}{}{}{}{}",
        hash, PRIV_URL_SIGN_SALT, appid, mid, userid
    ))
}

/// RSA 原始加密（无填充）+ 左补零到密钥长度，输出十六进制（对齐 Dart cryptoRSAEncrypt）
pub fn rsa_encrypt(data: &str, public_key_b64: &str) -> Result<String, String> {
    use base64::Engine;
    let der = base64::engine::general_purpose::STANDARD
        .decode(public_key_b64)
        .map_err(|e| format!("RSA 公钥 base64 解码失败: {}", e))?;
    // 解析两个 INTEGER：n 与 e
    let mut ints = Vec::new();
    let mut i = 0usize;
    while i + 1 < der.len() {
        if der[i] == 0x02 {
            let len = der[i + 1] as usize;
            if i + 2 + len <= der.len() {
                let slice = &der[i + 2..i + 2 + len];
                let slice = if slice.first() == Some(&0) { &slice[1..] } else { slice };
                ints.push(num_bigint::BigInt::from_bytes_be(num_bigint::Sign::Plus, slice));
                i += 2 + len;
                continue;
            }
        }
        i += 1;
    }
    if ints.len() < 2 {
        return Err("RSA 公钥 DER 解析失败".into());
    }
    // DER 中 AlgorithmIdentifier 也含 INTEGER，取最后两个才是 RSA 的 n 与 e
    let n_idx = ints.len() - 2;
    let modulus = &ints[n_idx];
    let exponent = &ints[n_idx + 1];
    let key_len = modulus.to_bytes_be().1.len();
    let input = data.as_bytes();
    if input.len() > key_len {
        return Err("待加密数据超过 RSA 密钥长度".into());
    }
    // 对齐 Dart: padded = Uint8List(keyLength); padded.setAll(0, input)
    // 即数据左对齐、右侧补零（非常规 RSA，但必须与社区接口行为一致）
    let mut padded = vec![0u8; key_len];
    padded[..input.len()].copy_from_slice(input);
    let m = num_bigint::BigInt::from_bytes_be(num_bigint::Sign::Plus, &padded);
    let c = m.modpow(exponent, modulus);
    let (_, bytes) = c.to_bytes_be();
    let mut hex = hex::encode(bytes);
    let target_len = key_len * 2;
    while hex.len() < target_len {
        hex.insert(0, '0');
    }
    Ok(hex.to_uppercase())
}

/// Web 端参数签名（对齐 Dart signatureWebParams）：
/// 先把每个 "key=value" 排序，再 md5(salt + 拼接 + salt)
pub fn signature_web_params(params: &std::collections::BTreeMap<String, String>) -> String {
    let mut parts: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect();
    parts.sort();
    let joined = parts.join("");
    md5_hex(&format!("{}{}{}", WEB_SIGNATURE_SALT, joined, WEB_SIGNATURE_SALT))
}

/// 登录时间戳签名（signParamsKey）
pub fn sign_params_key(clienttime_ms: i64) -> String {
    md5_hex(&format!(
        "{}{}{}{}",
        STANDARD_APPID, STANDARD_SIGNATURE_SALT, STANDARD_CLIENTVER, clienttime_ms
    ))
}

/// 生成 GUID 字符串（对齐 Dart generateGuid，用于派生 mid）
pub fn generate_guid() -> String {
    // Dart generateGuid 返回一个带连字符的 UUID 风格字符串；mid 派生只依赖其随机性
    let r1 = random_hex_16();
    let r2 = random_hex_16();
    format!("{}-{}-{}-{}-{}", &r1[0..8], &r1[8..12], &r1[12..16], &r2[0..4], &r2[4..16])
}

/// 根据 GUID 计算设备 mid（对齐 Dart calculateMid(md5(guid))）。
/// 本质是把 md5 的 32 位十六进制串当作大整数转成十进制字符串。
pub fn calculate_mid(guid: &str) -> String {
    let hex_str = md5_hex(guid);
    let value = num_bigint::BigInt::parse_bytes(hex_str.as_bytes(), 16)
        .unwrap_or_else(|| num_bigint::BigInt::from(0));
    value.to_string()
}

/// Android 请求参数签名（对齐 Dart signatureAndroidParams）：
/// md5(salt + 排序后的 "key=value" 拼接 + body + salt)
pub fn signature_android_params(params: &std::collections::BTreeMap<String, String>, data: &str) -> String {
    let params_str = params
        .iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect::<String>();
    md5_hex(&format!(
        "{}{}{}{}",
        STANDARD_SIGNATURE_SALT, params_str, data, STANDARD_SIGNATURE_SALT
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_known() {
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn aes_roundtrip_with_explicit_key_256() {
        // 上游 refresh 使用的 32 字节 key / 16 字节 iv
        let key = "90b8382a1bb4ccdcf063102053fd75b8";
        let iv = "f063102053fd75b8";
        let (ct, returned) = aes_encrypt("hello", Some(key), Some(iv));
        assert!(returned.is_none());
        let pt = aes_decrypt_hex(&ct, key, iv).unwrap();
        assert_eq!(pt, "hello");
    }

    #[test]
    fn aes_auto_key_returns_temp_key_and_roundtrips() {
        let (ct, temp) = aes_encrypt("hello", None, None);
        let temp = temp.expect("自动生成密钥应返回 tempKey");
        // 解密时传入 tempKey，内部做 MD5 派生（对齐 Dart cryptoAesDecrypt）
        let pt = aes_decrypt_with_key(&ct, &temp, None).unwrap();
        assert_eq!(pt, "hello");
    }

    #[test]
    fn signature_web_is_md5_hex() {
        let mut params = std::collections::BTreeMap::new();
        params.insert("appid".into(), "1005".into());
        params.insert("plat".into(), "4".into());
        let sig = signature_web_params(&params);
        assert_eq!(sig.len(), 32);
        assert!(sig.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(sig, signature_web_params(&params));
    }

    #[test]
    fn calculate_mid_is_decimal() {
        let mid = calculate_mid("test-guid");
        assert!(!mid.is_empty());
        assert!(mid.chars().all(|c| c.is_ascii_digit()), "mid 应为十进制字符串: {}", mid);
    }

    #[test]
    fn signature_android_is_md5_hex_and_order_stable() {
        let mut params = std::collections::BTreeMap::new();
        params.insert("plat".into(), "3".into());
        params.insert("appid".into(), "1005".into());
        let sig = signature_android_params(&params, "{\"mobile\":\"13800138000\"}");
        assert_eq!(sig.len(), 32);
        assert!(sig.chars().all(|c| c.is_ascii_hexdigit()));
        // BTreeMap 保证顺序稳定 → 相同输入签名一致
        assert_eq!(sig, signature_android_params(&params, "{\"mobile\":\"13800138000\"}"));
    }

    #[test]
    fn rsa_encrypt_produces_hex() {
        let out = rsa_encrypt("{\"a\":1}", STANDARD_RSA_PUBLIC_KEY_B64).unwrap();
        // 该公钥 DER 的 modulus 为 129 字节（0x81 开头，1032 bit），
        // 与 Dart pointycastle 解析一致：keyLength=(bitLength+7)/8=129 → 258 hex
        assert_eq!(out.len(), 258);
        assert!(out.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn aes_128_roundtrip_for_device_register() {
        // 设备注册使用 md5(tempKey) 前 16 字符作 key、后 16 字符作 iv
        let key = "a1b2c3";
        let plain = "{\"brand\":\"Redmi\",\"batteryLevel\":100}";
        let ct = aes_128_encrypt_b64(plain, key);
        assert!(!ct.is_empty());
        let back = aes_128_decrypt_b64(&ct, key).unwrap();
        assert_eq!(back, plain);
        // 不同 key 不能解出原文
        assert!(aes_128_decrypt_b64(&ct, "zzzzzz").is_none());
    }

    #[test]
    fn signature_register_uses_sorted_values_and_salt_1014() {
        let mut params = std::collections::BTreeMap::new();
        params.insert("part".into(), "1".into());
        params.insert("platid".into(), "1".into());
        params.insert("p".into(), "abc".into());
        let sig = signature_register_params(&params);
        // 值排序后为 1,1,abc → md5("1014" + "11abc" + "1014")
        assert_eq!(sig, md5_hex("101411abc1014"));
    }

    #[test]
    fn rsa_pkcs1_outputs_key_length_hex() {
        let out = rsa_encrypt_pkcs1("{\"aes\":\"abcdef\"}", STANDARD_RSA_PUBLIC_KEY_B64).unwrap();
        assert_eq!(out.len(), 258, "PKCS#1 密文应与密钥长度一致");
        assert!(out.chars().all(|c| c.is_ascii_hexdigit()));
        // PKCS#1 v1.5 含随机填充，两次结果不同
        let out2 = rsa_encrypt_pkcs1("{\"aes\":\"abcdef\"}", STANDARD_RSA_PUBLIC_KEY_B64).unwrap();
        assert_ne!(out, out2);
    }

    #[test]
    fn random_key6_is_lowercase_alnum() {
        let k = random_key6();
        assert_eq!(k.len(), 6);
        assert!(k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
    }
}
