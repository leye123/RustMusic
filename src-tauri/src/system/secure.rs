//! Windows DPAPI 封装：给"必须落盘但不该明文"的凭据做本地加密。
//!
//! 用 DPAPI 而不是自己管密钥：密钥由 Windows 按「当前用户 + 当前机器」派生并托管，
//! 我们既不需要保存主密钥，也不需要处理轮换；换机器/换用户解不开，正是想要的效果。
//!
//! 失败一律返回 `None`，由调用方决定回退策略（凭据类可以回退明文 + 告警，
//! 不能因为加密不可用就让用户无法登录）。

/// DPAPI 调用不带 UI：后台线程里弹不出对话框
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

#[cfg(windows)]
pub fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};

    if plain.is_empty() {
        return None;
    }
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() || output.cbData == 0 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData as _);
        Some(bytes)
    }
}

#[cfg(windows)]
pub fn unprotect(cipher: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

    if cipher.is_empty() {
        return None;
    }
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: cipher.len() as u32,
            pbData: cipher.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() || output.cbData == 0 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData as _);
        Some(bytes)
    }
}

/// 非 Windows：项目只发布 Windows 版，这里保持可编译即可
#[cfg(not(windows))]
pub fn protect(_plain: &[u8]) -> Option<Vec<u8>> {
    None
}

#[cfg(not(windows))]
pub fn unprotect(_cipher: &[u8]) -> Option<Vec<u8>> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keeps_content() {
        let plain = br#"{"token":"secret-token","mid":"abc"}"#;
        let cipher = protect(plain).expect("DPAPI 加密失败");
        assert_ne!(&cipher[..], &plain[..], "密文不应与明文相同");
        let back = unprotect(&cipher).expect("DPAPI 解密失败");
        assert_eq!(&back[..], &plain[..]);
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(unprotect(b"not-a-dpapi-blob").is_none());
    }
}
