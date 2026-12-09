//! 性能测试：真实测量数据库查询、分页、环形缓冲吞吐。
//! 目标值只实测报告，不空口宣称达标。
//! 运行：cargo test --test performance -- --nocapture

use std::sync::{Arc, Mutex};
use std::time::Instant;

/// 吞吐类测试必须串行：并行跑测到的是 CPU 争用而不是吞吐。
/// 实测并行时重采样器吞吐会从 25x 实时掉到 20x 以下，阈值断言偶发失败。
static PERF_SERIAL: Mutex<()> = Mutex::new(());

fn perf_guard() -> std::sync::MutexGuard<'static, ()> {
    PERF_SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

use rustmusic_lib::audio::ring_buffer::PcmRingBuffer;
use rustmusic_lib::database::connection::Db;
use rustmusic_lib::database::repositories::{directory_repo, song_repo};
use rustmusic_lib::domain::song::Song;
use rustmusic_lib::library::Scanner;

fn db_path(name: &str) -> std::path::PathBuf {
    // 用线程 ID 区分，避免并行测试共用同一 DB 文件产生竞态
    let tid = format!("{:?}", std::thread::current().id()).replace(|c: char| !c.is_ascii_alphanumeric(), "");
    std::env::temp_dir().join(format!("rustmusic_perf_{}_{}.db", name, tid))
}

fn test_db(name: &str) -> Db {
    let path = db_path(name);
    let _ = std::fs::remove_file(&path);
    Db::open(path).unwrap()
}

#[test]
fn perf_insert_10000_songs() {
    let _guard = perf_guard();
    let db = test_db("insert");
    let conn = db.conn.lock().unwrap();
    let start = Instant::now();
    for i in 0..10000 {
        let s = Song::new_local(
            format!("歌曲{}", i), format!("歌手{}", i % 500),
            format!("专辑{}", i % 1000), 200,
            format!("C:/music/{}.mp3", i), 1000, 5000,
        );
        song_repo::upsert_local(&conn, &s).unwrap();
    }
    let insert = start.elapsed();
    let count = song_repo::count_songs(&conn, None).unwrap();
    assert_eq!(count, 10000);
    println!("[PERF] 插入 10000 首: {:?}", insert);

    // 分页查询性能
    let start = Instant::now();
    let page = song_repo::query_songs(&conn, None, 50, 5000).unwrap();
    let query = start.elapsed();
    assert_eq!(page.len(), 50);
    println!("[PERF] 10000 首中分页查询(offset=5000,limit=50): {:?}", query);

    // 搜索性能
    let start = Instant::now();
    let results = song_repo::query_songs(&conn, Some("歌手42"), 50, 0).unwrap();
    let search = start.elapsed();
    println!("[PERF] 搜索(歌手42): {:?}, 命中 {} 首", search, results.len());
    assert!(!results.is_empty());
}

#[test]
fn perf_ring_buffer_throughput() {
    let _guard = perf_guard();
    let rb = PcmRingBuffer::new(192_000);
    let chunk = vec![0.5f32; 1024];
    let iterations = 100_000;
    let start = Instant::now();
    let mut pushed = 0usize;
    let mut popped = 0usize;
    for _ in 0..iterations {
        pushed += rb.push(&chunk);
        let mut out = [0.0f32; 512];
        popped += rb.pop_into(&mut out);
    }
    let elapsed = start.elapsed();
    let samples = popped;
    let per_sec = samples as f64 / elapsed.as_secs_f64();
    println!("[PERF] 环形缓冲: 推送 {} 样本, 消费 {} 样本, 耗时 {:?}", pushed, popped, elapsed);
    println!("[PERF] 吞吐: {:.0} 样本/秒 ({:.1}x 实时@48kHz)", per_sec, per_sec / 48000.0);
    // 无锁缓冲应远超实时需求
    assert!(per_sec > 48000.0 * 10.0, "吞吐应至少 10x 实时");
}

#[test]
fn perf_resampler_throughput() {
    // 重采样器吞吐：44.1kHz -> 48kHz 立体声（最常见的场景），多相 FIR 64 抽头。
    // 阈值 10x 实时：串行实测当前 25.2x，去掉 FIR 快速路径时是 8.1x。
    // 10x 既能抓住「快速路径被删掉」这类回退，又给机器负载留出 2.5 倍余量；
    // 原来的 20x 只比实测高 25%，并行跑时会被 CPU 争用打到偶发失败。
    use rustmusic_lib::audio::resampler::Resampler;
    let _guard = perf_guard();
    let src = 44100u32;
    let dst = 48000u32;
    let mut r = Resampler::new(src, dst, 2, 2);
    let pkt = vec![0.25f32; 1152 * 2];
    let mut out = Vec::new();
    let iterations = 300;
    let start = Instant::now();
    let mut total = 0usize;
    for _ in 0..iterations {
        out.clear();
        r.process(&pkt, src, 2, &mut out);
        total += out.len();
    }
    let elapsed = start.elapsed();
    let per_sec = total as f64 / elapsed.as_secs_f64();
    println!("[PERF] 重采样 44.1k->48k 立体声: {} 样本, 耗时 {:?}", total, elapsed);
    println!(
        "[PERF] 吞吐: {:.0} 样本/秒 ({:.1}x 实时@48kHz)",
        per_sec,
        per_sec / 48000.0
    );
    assert!(per_sec > 48000.0 * 10.0, "重采样吞吐应至少 10x 实时");
}

#[test]
fn perf_scan_1000_files_fingerprint() {
    let _guard = perf_guard();
    let db = Arc::new(test_db("scan"));
    let tmp = std::env::temp_dir().join(format!("rustmusic_perf_scan_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    // 生成 1000 个假音频文件（扫描器只按扩展名+指纹判断）
    for i in 0..1000 {
        let _ = std::fs::write(tmp.join(format!("{}.mp3", i)), b"dummy");
    }
    {
        let conn = db.conn.lock().unwrap();
        directory_repo::add_directory(&conn, tmp.to_string_lossy().as_ref()).unwrap();
    }
    let scanner = Scanner::new(db.clone());

    // 首次扫描（解析失败的假文件会计入 errors，但指纹会记录）
    let start = Instant::now();
    let r1 = scanner.scan(|_| {}).unwrap();
    let first = start.elapsed();
    println!("[PERF] 首次扫描 1000 文件: {:?}, scanned={}, errors={}", first, r1.scanned, r1.errors);

    // 增量扫描（假文件无有效元数据，可能未入库，因此这里主要测遍历开销）
    let start = Instant::now();
    let _r2 = scanner.scan(|_| {}).unwrap();
    let incremental = start.elapsed();
    println!("[PERF] 增量扫描 1000 文件: {:?}", incremental);
    std::fs::remove_dir_all(&tmp).ok();
}
