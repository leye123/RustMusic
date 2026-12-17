//! 专辑封面视觉预处理（动态氛围背景）。
//!
//! 性能约束（来自需求）：动态背景必须「切歌时生成、不持续计算」。
//! 所以这里一次性产出两样东西并缓存：
//! - 配色（Primary / Secondary / Accent / Background），供前端生成低饱和渐变；
//! - 预处理好的模糊小图（64x64），前端直接拉伸当背景，不用 CSS 实时模糊大图。
//!
//! 全部是纯 CPU 计算，必须在后台任务里跑，不能阻塞音频线程和 UI 主线程。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumVisual {
    /// 主色：出现最多的有色像素
    pub primary: String,
    /// 次色：出现第二多的有色像素
    pub secondary: String,
    /// 强调色：饱和度最高的那一档
    pub accent: String,
    /// 背景色：主色降饱和 + 压暗，用于渐变底色
    pub background: String,
    /// 预处理好的模糊封面路径（前端用 asset 协议读取）；生成失败时为 None
    pub blurred: Option<String>,
}

impl AlbumVisual {
    /// 封面缺失或读取失败时的兜底（深蓝灰 + 品牌紫强调）
    pub fn fallback() -> Self {
        Self {
            primary: "#4a5a7a".into(),
            secondary: "#39465f".into(),
            accent: "#6d6cf5".into(),
            background: "#161b26".into(),
            blurred: None,
        }
    }
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if (max - r).abs() < f32::EPSILON {
        ((g - b) / d).rem_euclid(6.0)
    } else if (max - g).abs() < f32::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    (
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn to_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{:02x}{:02x}{:02x}", r, g, b)
}

/// 模糊封面的缓存路径：与原图同目录，文件名加 `-blur64` 后缀。
pub fn blurred_path_for(cover: &Path) -> PathBuf {
    let stem = cover
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("cover");
    cover.with_file_name(format!("{}-blur64.jpg", stem))
}

/// 从封面图片提取配色，并生成一张 64x64 的模糊小图。
///
/// 缩到 64x64 本身就等价于一次强模糊，再配合双线性放大，
/// 前端拿它当背景完全不需要实时模糊，省掉持续的重绘开销。
pub fn build(cover: &Path) -> Result<AlbumVisual, String> {
    // 先快速缩到 128x128 并立即释放原图，避免高分辨率封面（如 3000x3000）
    // 在后续 Gaussian 缩放与统计阶段长时间占用数十 MB 解码内存。
    let base = {
        let img = image::open(cover).map_err(|e| format!("读取封面失败: {}", e))?;
        img.resize(128, 128, image::imageops::FilterType::Triangle)
    };

    // ---- 配色：缩到 48x48 后按 6 档量化统计频次 ----
    let small = base
        .resize(48, 48, image::imageops::FilterType::Triangle)
        .to_rgb8();
    type ColorBucket = (u32, u64, u64, u64);
    let mut buckets: HashMap<(u8, u8, u8), ColorBucket> = HashMap::new();
    for p in small.pixels() {
        let [r, g, b] = p.0;
        let e = buckets.entry((r / 43, g / 43, b / 43)).or_insert((0, 0, 0, 0));
        e.0 += 1;
        e.1 += r as u64;
        e.2 += g as u64;
        e.3 += b as u64;
    }
    let mut colors: Vec<(u32, f32, f32, f32)> = buckets
        .into_values()
        .map(|(n, r, g, b)| {
            let f = n.max(1) as f32;
            (n, r as f32 / f, g as f32 / f, b as f32 / f)
        })
        .collect();
    colors.sort_by_key(|c| std::cmp::Reverse(c.0));

    // 只让有饱和度的颜色参与选色：黑白封面不该把背景刷成纯灰
    let colorful: Vec<(f32, f32, f32)> = colors
        .iter()
        .map(|(_, r, g, b)| rgb_to_hsl(*r, *g, *b))
        .filter(|(_, s, l)| *s > 0.18 && *l > 0.12 && *l < 0.88)
        .collect();

    let mut out = AlbumVisual::fallback();
    if colorful.len() >= 2 {
        let (h1, s1, l1) = colorful[0];
        let (h2, s2, l2) = colorful[1];
        let accent = colorful
            .iter()
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .copied()
            .unwrap_or((h1, s1, l1));
        let primary = hsl_to_rgb(h1, (s1 * 0.85).min(1.0), l1.clamp(0.35, 0.7));
        let secondary = hsl_to_rgb(h2, (s2 * 0.8).min(1.0), l2.clamp(0.28, 0.6));
        let accent_rgb = hsl_to_rgb(accent.0, accent.1.min(1.0), accent.2.clamp(0.45, 0.72));
        // 背景：主色大幅降饱和 + 压暗，保证歌词与文字对比度
        let background = hsl_to_rgb(h1, (s1 * 0.35).min(0.4), 0.12);
        out.primary = to_hex(primary.0, primary.1, primary.2);
        out.secondary = to_hex(secondary.0, secondary.1, secondary.2);
        out.accent = to_hex(accent_rgb.0, accent_rgb.1, accent_rgb.2);
        out.background = to_hex(background.0, background.1, background.2);
    }

    // ---- 模糊图：已存在且非空就直接复用，不重复生成 ----
    let blurred = blurred_path_for(cover);
    let fresh = std::fs::metadata(&blurred).map(|m| m.len() > 0).unwrap_or(false);
    if !fresh {
        let tiny = base.resize(64, 64, image::imageops::FilterType::Gaussian);
        if let Err(e) = tiny.save(&blurred) {
            eprintln!("[visual] 生成模糊封面失败（{}）：{}", blurred.display(), e);
        }
    }
    if std::fs::metadata(&blurred).map(|m| m.len() > 0).unwrap_or(false) {
        out.blurred = Some(blurred.to_string_lossy().into_owned());
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_solid_png(path: &Path, r: u8, g: u8, b: u8) {
        let img = image::RgbImage::from_pixel(96, 96, image::Rgb([r, g, b]));
        img.save(path).unwrap();
    }

    #[test]
    fn dominant_color_follows_the_cover() {
        let path = std::env::temp_dir().join("rustmusic_visual_blue.png");
        write_solid_png(&path, 30, 80, 200);
        let v = build(&path).unwrap();
        let parse = |hex: &str| {
            let h = hex.trim_start_matches('#');
            (
                u8::from_str_radix(&h[0..2], 16).unwrap(),
                u8::from_str_radix(&h[2..4], 16).unwrap(),
                u8::from_str_radix(&h[4..6], 16).unwrap(),
            )
        };
        let (r, _, b) = parse(&v.primary);
        assert!(r < b, "蓝色封面的主色 R 应小于 B，实际 {}", v.primary);
        let (br, bg, bb) = parse(&v.background);
        assert!(br.max(bg).max(bb) < 80, "背景色必须压暗，实际 {}", v.background);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn blurred_cover_is_generated_and_reused() {
        let path = std::env::temp_dir().join("rustmusic_visual_blur.png");
        write_solid_png(&path, 200, 60, 60);
        let blurred = blurred_path_for(&path);
        let _ = std::fs::remove_file(&blurred);

        let first = build(&path).unwrap();
        assert!(first.blurred.is_some(), "应生成模糊封面");
        assert!(blurred.exists(), "模糊封面文件应落盘");

        // 第二次不应重新生成：记录修改时间，重复调用后应保持不变
        let mtime = std::fs::metadata(&blurred).unwrap().modified().unwrap();
        let second = build(&path).unwrap();
        let mtime2 = std::fs::metadata(&blurred).unwrap().modified().unwrap();
        assert_eq!(mtime, mtime2, "已缓存的模糊封面不应重复生成");
        assert_eq!(first.blurred, second.blurred);

        std::fs::remove_file(&path).ok();
        std::fs::remove_file(&blurred).ok();
    }

    #[test]
    fn grayscale_cover_falls_back_instead_of_pure_gray() {
        let path = std::env::temp_dir().join("rustmusic_visual_gray.png");
        write_solid_png(&path, 128, 128, 128);
        let v = build(&path).unwrap();
        assert_eq!(v.accent, AlbumVisual::fallback().accent, "灰度封面应走兜底配色");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn missing_file_returns_error_not_panic() {
        let path = std::env::temp_dir().join("rustmusic_visual_missing.png");
        assert!(build(&path).is_err());
    }
}
