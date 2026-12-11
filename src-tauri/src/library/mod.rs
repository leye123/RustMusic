pub mod metadata;
pub mod scanner;
pub mod watcher;

pub use scanner::{ScanProgress, ScanResult, Scanner};

/// 判断某个文件路径是否真的位于已登记的音乐目录内。
///
/// 删除物理文件前必须过这一关：数据库里的 local_path 只应来自扫描器，
/// 但一旦被写坏（迁移、手工改库、旧版本 bug），没有前缀校验就会删到任意文件。
/// 比较基于规范化路径 + 目录边界，/music 不会匹配 /music2。
pub fn path_within_roots(path: &std::path::Path, roots: &[std::path::PathBuf]) -> bool {
    let Ok(canonical) = std::fs::canonicalize(path) else {
        return false;
    };
    roots.iter().any(|root| {
        std::fs::canonicalize(root)
            .map(|r| canonical.starts_with(&r) && canonical != r)
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod safety_tests {
    use super::*;

    #[test]
    fn boundary_is_a_real_directory_boundary() {
        let base = std::env::temp_dir().join(format!("rustmusic_path_test_{}", std::process::id()));
        let inside = base.join("music");
        let sibling = base.join("music2");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let file_in = inside.join("a.mp3");
        let file_sibling = sibling.join("b.mp3");
        std::fs::write(&file_in, b"x").unwrap();
        std::fs::write(&file_sibling, b"x").unwrap();

        let roots = vec![inside.clone()];
        assert!(path_within_roots(&file_in, &roots), "目录内文件应通过");
        assert!(!path_within_roots(&file_sibling, &roots), "同前缀的兄弟目录不能被当成目录内");
        assert!(!path_within_roots(&inside, &roots), "目录本身不应被当成可删文件");
        assert!(!path_within_roots(&base.join("nope.mp3"), &roots), "不存在的路径直接拒绝");

        let _ = std::fs::remove_dir_all(&base);
    }
}