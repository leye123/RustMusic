//! 数据存储位置管理。
//!
//! 默认所有数据都在应用数据目录（`%APPDATA%\com.rustmusic.app`）：
//! 数据库、封面缓存、云端音频缓存、歌词缓存、酷狗登录会话。
//!
//! 用户可以把数据迁到别的盘（例如机械盘/大容量盘），做法是：
//! 在**默认目录**里放一个 `storage.json` 指针，指向真正的数据目录。
//! 这样即使数据库本身被移走，启动时也能先找到指针。

use std::path::{Path, PathBuf};

/// 指针文件名（始终放在默认应用数据目录下）
pub const POINTER_FILE: &str = "storage.json";

/// 会被清理的纯缓存子目录（删除后可随时重新提取或下载，不含用户主动导入的资源）
pub const CACHE_SUBDIRS: [&str; 4] = ["covers", "remote_audio", "remote_covers", "remote_lyrics"];

/// 会随数据目录迁移一并复制的子目录（含缓存目录 + 自定义背景 + 用户导入绑定歌词）
pub const DATA_SUBDIRS: [&str; 6] = [
    "covers",
    "remote_audio",
    "remote_covers",
    "remote_lyrics",
    "backgrounds",
    "imported_lyrics",
];

/// 会随数据目录迁移一并复制的顶层数据与加密会话文件
pub const DATA_FILES: [&str; 4] = [
    "rustmusic.db",
    "kugou_session.bin",
    "kugou_session.json",
    "netease_session.json",
];

/// 解析真实数据目录：有指针且有效则用指针，否则用默认目录。
pub fn resolve_data_dir(base: &Path) -> PathBuf {
    let pointer = base.join(POINTER_FILE);
    let Ok(text) = std::fs::read_to_string(&pointer) else {
        return base.to_path_buf();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return base.to_path_buf();
    };
    match v.get("data_dir").and_then(|x| x.as_str()) {
        Some(s) if !s.trim().is_empty() => PathBuf::from(s),
        _ => base.to_path_buf(),
    }
}

/// 写入指针（指向自定义数据目录）
pub fn save_pointer(base: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(base)?;
    let value = serde_json::json!({
        "data_dir": target.to_string_lossy(),
        "updated_at": crate::domain::song::now_secs(),
    });
    let text = serde_json::to_string_pretty(&value)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    // 先写临时文件再改名，避免断电留下半截指针
    let tmp = base.join(format!("{}.tmp", POINTER_FILE));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, base.join(POINTER_FILE))
}

/// 删除指针（回到默认目录）
pub fn clear_pointer(base: &Path) -> std::io::Result<()> {
    let p = base.join(POINTER_FILE);
    if p.exists() {
        std::fs::remove_file(p)?;
    }
    Ok(())
}

/// 目录占用（递归求和，忽略 .part 这类中间文件）
pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            total += dir_size(&p);
        } else if p.is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    total
}

/// 复制目录树，返回复制的字节数。`.part` 等中间文件会被跳过。
pub fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<u64> {
    if !src.exists() {
        return Ok(0);
    }
    std::fs::create_dir_all(dst)?;
    let mut bytes = 0u64;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            bytes += copy_dir_all(&path, &target)?;
        } else if path.is_file() {
            if is_temp_artifact(&path) {
                continue;
            }
            std::fs::copy(&path, &target)?;
            bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    Ok(bytes)
}

fn is_temp_artifact(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("part") | Some("tmp") | Some("download")
    )
}

/// 检查目录是否可写（创建目录 + 写探针文件）
pub fn ensure_writable(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("无法创建目录：{}", e))?;
    let probe = dir.join(".write_test");
    std::fs::write(&probe, b"ok").map_err(|e| format!("目录不可写：{}", e))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// 判断 target 是否落在 base 里面（避免自己复制自己）
pub fn is_inside(child: &Path, parent: &Path) -> bool {
    let Ok(child) = child.canonicalize_or_self() else {
        return false;
    };
    let Ok(parent) = parent.canonicalize_or_self() else {
        return false;
    };
    child != parent && child.starts_with(&parent)
}

/// canonicalize 失败时用绝对路径兜底（目标目录可能还不存在）
trait CanonicalizeOrSelf {
    fn canonicalize_or_self(&self) -> std::io::Result<PathBuf>;
}

impl CanonicalizeOrSelf for Path {
    fn canonicalize_or_self(&self) -> std::io::Result<PathBuf> {
        match self.canonicalize() {
            Ok(p) => Ok(p),
            Err(_) => {
                if self.is_absolute() {
                    Ok(self.to_path_buf())
                } else {
                    Ok(std::env::current_dir()?.join(self))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rm_storage_test_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_defaults_without_pointer() {
        let base = temp_dir("no_pointer");
        assert_eq!(resolve_data_dir(&base), base);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn pointer_roundtrip_and_clear() {
        let base = temp_dir("pointer");
        let target = base.join("custom");
        std::fs::create_dir_all(&target).unwrap();

        save_pointer(&base, &target).unwrap();
        assert_eq!(resolve_data_dir(&base), target);

        clear_pointer(&base).unwrap();
        assert_eq!(resolve_data_dir(&base), base);

        // 指针损坏时回落到默认目录，不能让应用起不来
        std::fs::write(base.join(POINTER_FILE), b"{not json").unwrap();
        assert_eq!(resolve_data_dir(&base), base);

        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn copy_dir_skips_temp_files() {
        let base = temp_dir("copy");
        let src = base.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.jpg"), b"12345").unwrap();
        std::fs::write(src.join("b.part"), b"ignored").unwrap();
        std::fs::write(src.join("sub/c.txt"), b"abc").unwrap();

        let dst = base.join("dst");
        let bytes = copy_dir_all(&src, &dst).unwrap();
        assert_eq!(bytes, 8);
        assert!(dst.join("a.jpg").exists());
        assert!(dst.join("sub/c.txt").exists());
        assert!(!dst.join("b.part").exists());

        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn detects_nested_target() {
        let base = temp_dir("nested");
        let inner = base.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        assert!(is_inside(&inner, &base));
        assert!(!is_inside(&base, &inner));
        std::fs::remove_dir_all(&base).ok();
    }
}
