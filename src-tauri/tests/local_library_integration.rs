//! 本地音乐库集成测试：生成真实 WAV 文件，验证扫描 -> 元数据 -> 入库 -> 查询全链路。
//! 注意：此测试依赖 rustmusic_lib 作为库，需要 crate-type 包含 rlib（已配置）。

use std::sync::Arc;

use rustmusic_lib::database::connection::Db;

fn test_db(name: &str) -> Db {
    let path = std::env::temp_dir().join(format!("rustmusic_e2e_{}.db", name));
    let _ = std::fs::remove_file(&path);
    Db::open(path).unwrap()
}
use rustmusic_lib::database::repositories::{directory_repo, song_repo};
use rustmusic_lib::library::Scanner;

/// 生成一个最小的合法 16-bit PCM WAV 文件（1 秒静音，8kHz 单声道）
fn write_test_wav(path: &std::path::Path) {
    let sample_rate = 8000u32;
    let bits = 16u16;
    let channels = 1u16;
    let num_samples = sample_rate;
    let data_len = num_samples * (bits / 8) as u32 * channels as u32;
    let mut bytes = Vec::new();
    // RIFF header
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    // fmt chunk
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * channels as u32 * (bits / 8) as u32).to_le_bytes());
    bytes.extend_from_slice(&(channels * (bits / 8)).to_le_bytes());
    bytes.extend_from_slice(&bits.to_le_bytes());
    // data chunk
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    bytes.extend(std::iter::repeat(0u8).take(data_len as usize));
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn end_to_end_scan_and_query_real_wav() {
    let tmp = std::env::temp_dir().join("rustmusic_e2e_wav");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    write_test_wav(&tmp.join("测试歌曲.wav"));

    let db = Arc::new(test_db("scan"));
    {
        let conn = db.conn.lock().unwrap();
        directory_repo::add_directory(&conn, tmp.to_string_lossy().as_ref()).unwrap();
    }

    let scanner = Scanner::new(db.clone());
    let result = scanner.scan(|_| {}).unwrap();

    assert_eq!(result.added, 1, "应扫描到 1 个新文件");
    assert_eq!(result.errors, 0, "不应有解析错误");

    let conn = db.conn.lock().unwrap();
    let all = song_repo::query_songs(&conn, None, 10, 0).unwrap();
    assert_eq!(all.len(), 1);
    // 无元数据时用文件名作为歌名
    assert_eq!(all[0].title, "测试歌曲");
    // 时长约 1 秒
    assert!((1..=2).contains(&all[0].duration), "duration={}", all[0].duration);
    assert!(all[0].local_path.as_ref().unwrap().ends_with("测试歌曲.wav"));
    drop(conn);

    // 增量扫描：未变化文件应被跳过
    let result2 = scanner.scan(|_| {}).unwrap();
    assert_eq!(result2.added, 0);
    assert_eq!(result2.skipped, 1, "未变化文件应被跳过");

    std::fs::remove_dir_all(&tmp).ok();
}

#[test]
fn deleted_file_is_cleaned_on_rescan() {
    let tmp = std::env::temp_dir().join("rustmusic_e2e_delete");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("toremove.wav");
    write_test_wav(&file);

    let db = Arc::new(test_db("delete"));
    {
        let conn = db.conn.lock().unwrap();
        directory_repo::add_directory(&conn, tmp.to_string_lossy().as_ref()).unwrap();
    }
    let scanner = Scanner::new(db.clone());
    scanner.scan(|_| {}).unwrap();
    {
        let conn = db.conn.lock().unwrap();
        assert_eq!(song_repo::count_songs(&conn, None).unwrap(), 1);
    }
    // 删除文件后重新扫描
    std::fs::remove_file(&file).unwrap();
    let result = scanner.scan(|_| {}).unwrap();
    assert_eq!(result.removed, 1, "删除文件应被清理");
    {
        let conn = db.conn.lock().unwrap();
        assert_eq!(song_repo::count_songs(&conn, None).unwrap(), 0);
    }
    std::fs::remove_dir_all(&tmp).ok();
}
