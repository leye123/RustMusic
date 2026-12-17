//! 自定义背景引擎：本地图片归一化落盘 + 后端预渲染高斯模糊 + 设置持久化。
//!
//! 性能与安全约束：
//! - **零实时全屏 CSS 模糊**：当用户开启背景模糊（`blur > 0`）时，由 Rust 后台线程
//!   在缩放后的低分辨率缓冲（最长边 ≤ 480px）上预生成高斯模糊 JPEG（约 15–35 KB），
//!   前端直接拉伸渲染，保持与 v0.6.9 一致的低 WebView2 显存与内存占用；
//! - **严格目录边界**：所有自定义背景图片统一存放在 `data_dir/backgrounds/`（已由
//!   `asset_protocol_scope` 自动放行，且随数据目录迁移一起搬家），不信任前端传入的任意磁盘路径；
//! - **自动清理陈旧文件**：每次更换图片或调整模糊度都会自动删除旧文件，避免磁盘堆积。

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::DynamicImage;
use serde::{Deserialize, Serialize};

use crate::database::repositories::settings_repo;

/// SQLite `settings` 表键名
pub const SETTINGS_KEY: &str = "custom_background";

/// 允许单次导入的图片最大原始字节数（12 MiB）
const MAX_IMPORT_BYTES: usize = 12 * 1024 * 1024;
/// 归一化后保存的清晰背景最大宽高（兼顾 1080p 清晰度与 GPU 纹理占用）
const MAX_SHARP_WIDTH: u32 = 1920;
const MAX_SHARP_HEIGHT: u32 = 1080;
/// 预模糊图最大宽高（480×320 双线性拉伸在模糊态下完全平滑且显存 < 0.7 MB）
const MAX_BLUR_WIDTH: u32 = 480;
const MAX_BLUR_HEIGHT: u32 = 320;

/// 自定义背景完整配置（前后端共享数据结构）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomBackgroundConfig {
    /// `"none"`（默认样式）| `"preset"`（内置精选渐变）| `"color"`（自定义纯色/渐变）| `"image"`（本地图片）
    pub mode: String,
    /// 内置精选渐变 ID
    pub preset_id: String,
    /// 自定义主色 `#rrggbb`
    pub color: String,
    /// 自定义渐变次色 `#rrggbb`；空串表示纯色
    pub color_secondary: String,
    /// 自定义渐变角度（0..=359）
    pub gradient_angle: u16,
    /// 存储在 `data_dir/backgrounds/` 下的清晰背景图路径
    pub image_path: Option<String>,
    /// 对应当前 `blur` 值的预模糊背景图路径（`blur == 0` 时为 `None`）
    pub blurred_path: Option<String>,
    /// 图片填充方式：`"cover"` | `"contain"`
    pub fit: String,
    /// 背景模糊强度：0..=100（0 表示原始清晰）
    pub blur: u8,
    /// 护眼遮罩强度：0..=90（自动叠加暗/亮柔光遮罩保障文字对比度）
    pub overlay: u8,
    /// 面板不透明度：20..=95（数值越低越通透，越高越接近实体卡片）
    pub surface_opacity: u8,
    /// 是否同步将自定义背景应用于沉浸歌词页
    pub apply_to_lyrics: bool,
}

impl Default for CustomBackgroundConfig {
    fn default() -> Self {
        Self {
            mode: "none".into(),
            preset_id: "nebula".into(),
            color: "#1b233a".into(),
            color_secondary: "#2d1f3d".into(),
            gradient_angle: 135,
            image_path: None,
            blurred_path: None,
            fit: "cover".into(),
            blur: 0,
            overlay: 36,
            surface_opacity: 68,
            apply_to_lyrics: false,
        }
    }
}

/// 自定义背景图片存放目录（位于用户数据目录内，自动受 `asset_protocol_scope` 保护）
pub fn backgrounds_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backgrounds")
}

/// 校验并归一化 `#rrggbb` 十六进制颜色字符串
pub fn normalize_hex_color(raw: &str, allow_empty: bool, fallback: &str) -> String {
    let t = raw.trim();
    if t.is_empty() && allow_empty {
        return String::new();
    }
    let hex = t.strip_prefix('#').unwrap_or(t);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!("#{}", hex.to_ascii_lowercase());
    }
    if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let chars: Vec<char> = hex.to_ascii_lowercase().chars().collect();
        return format!(
            "#{}{}{}{}{}{}",
            chars[0], chars[0], chars[1], chars[1], chars[2], chars[2]
        );
    }
    fallback.to_string()
}

/// 归一化背景配置字段（不触碰磁盘路径校验，由调用方单独约束目录边界）
pub fn sanitize_config(mut cfg: CustomBackgroundConfig) -> CustomBackgroundConfig {
    cfg.mode = match cfg.mode.trim().to_ascii_lowercase().as_str() {
        "preset" => "preset".into(),
        "color" => "color".into(),
        "image" => "image".into(),
        _ => "none".into(),
    };
    let preset = cfg.preset_id.trim();
    cfg.preset_id = if preset.is_empty() || preset.len() > 32 {
        "nebula".into()
    } else {
        preset.to_string()
    };
    cfg.color = normalize_hex_color(&cfg.color, false, "#1b233a");
    cfg.color_secondary = normalize_hex_color(&cfg.color_secondary, true, "");
    cfg.gradient_angle %= 360;
    cfg.fit = match cfg.fit.trim().to_ascii_lowercase().as_str() {
        "contain" => "contain".into(),
        _ => "cover".into(),
    };
    cfg.blur = cfg.blur.min(100);
    cfg.overlay = cfg.overlay.min(90);
    cfg.surface_opacity = cfg.surface_opacity.clamp(20, 95);
    cfg
}

/// 确认给定路径严格落在 `backgrounds_dir` 内部且文件真实存在（防止路径穿越）
fn resolve_managed_file(bg_dir: &Path, raw: &Option<String>) -> Option<PathBuf> {
    let raw_str = raw.as_deref()?.trim();
    if raw_str.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw_str);
    let file_name = path.file_name()?;
    let candidate = bg_dir.join(file_name);
    if !candidate.is_file() {
        return None;
    }
    // 进一步用规范化路径确认位于 bg_dir 下
    let canon_dir = std::fs::canonicalize(bg_dir).ok()?;
    let canon_file = std::fs::canonicalize(&candidate).ok()?;
    if canon_file.starts_with(&canon_dir) {
        Some(candidate)
    } else {
        None
    }
}

/// 从数据库读取自定义背景配置，并核对磁盘图片是否仍然有效
pub fn load_config(conn: &rusqlite::Connection, data_dir: &Path) -> CustomBackgroundConfig {
    let raw = settings_repo::get(conn, SETTINGS_KEY).ok().flatten();
    let mut cfg = raw
        .and_then(|s| serde_json::from_str::<CustomBackgroundConfig>(&s).ok())
        .map(sanitize_config)
        .unwrap_or_default();

    let bg_dir = backgrounds_dir(data_dir);
    cfg.image_path = resolve_managed_file(&bg_dir, &cfg.image_path)
        .map(|p| p.to_string_lossy().into_owned());
    cfg.blurred_path = if cfg.blur > 0 {
        resolve_managed_file(&bg_dir, &cfg.blurred_path)
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };

    // 若之前选的图片已被外部删掉，回退到默认样式以免白屏或裂图
    if cfg.mode == "image" && cfg.image_path.is_none() {
        cfg.mode = "none".into();
    }
    cfg
}

/// 持久化自定义背景配置到数据库
pub fn save_config(
    conn: &rusqlite::Connection,
    cfg: &CustomBackgroundConfig,
) -> Result<(), String> {
    let json = serde_json::to_string(cfg).map_err(|e| format!("序列化背景配置失败：{}", e))?;
    settings_repo::set(conn, SETTINGS_KEY, &json).map_err(|e| format!("保存背景配置失败：{}", e))
}

/// 将图片编码为指定质量的 JPEG 字节流
fn encode_jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let rgb = img.to_rgb8();
    let mut buf = Cursor::new(Vec::new());
    let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
    enc.encode_image(&rgb)
        .map_err(|e| format!("编码背景图片失败：{}", e))?;
    Ok(buf.into_inner())
}

/// 原子写盘（先写临时文件再重命名，避免读取半成品图片）
fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = target.with_extension("jpg.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("写入背景图片失败：{}", e))?;
    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("保存背景图片失败：{}", e)
    })?;
    Ok(())
}

/// 生成与原图对应的预模糊小图（`blur` 为 1..=100）
fn build_blurred_image(img: &DynamicImage, blur: u8) -> DynamicImage {
    let small = if img.width() > MAX_BLUR_WIDTH || img.height() > MAX_BLUR_HEIGHT {
        img.resize(MAX_BLUR_WIDTH, MAX_BLUR_HEIGHT, FilterType::Triangle)
    } else {
        img.clone()
    };
    let sigma = 1.2 + (blur.clamp(1, 100) as f32 / 100.0) * 14.0;
    let blurred_rgba = image::imageops::blur(&small, sigma);
    DynamicImage::ImageRgba8(blurred_rgba)
}

/// 计算原图对应某模糊等级的目标文件名：`<stem>-b<blur>.jpg`
fn blurred_file_for(sharp_path: &Path, blur: u8) -> PathBuf {
    let stem = sharp_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("bg");
    sharp_path.with_file_name(format!("{}-b{}.jpg", stem, blur))
}

/// 删除 `backgrounds_dir` 中除 `keep` 列表以外的所有陈旧文件
fn prune_background_files(bg_dir: &Path, keep: &[&Path]) {
    let Ok(entries) = std::fs::read_dir(bg_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let should_keep = keep.iter().any(|k| k.file_name() == p.file_name());
        if !should_keep {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// 导入新图片：Base64 解码 → 校验与缩放到 ≤1920×1080 → 落盘 → 按需预渲染模糊图 → 清理旧图。
/// 必须在阻塞线程池（`spawn_blocking`）中调用。
pub fn import_image_from_base64(
    data_dir: &Path,
    data_base64: &str,
    blur: u8,
) -> Result<(String, Option<String>), String> {
    let trimmed = data_base64.trim();
    // 兼容 data URL（`data:image/jpeg;base64,...`）与纯 Base64
    let payload = trimmed
        .split_once(",")
        .map(|(_, b64)| b64)
        .unwrap_or(trimmed);
    if payload.is_empty() {
        return Err("图片数据为空，请重新选择图片".into());
    }
    let raw_bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|_| "图片数据格式无效，请重新选择图片".to_string())?;
    import_image_bytes(data_dir, &raw_bytes, blur)
}

/// 从原始图像字节导入背景（供命令与单元测试共用）
pub fn import_image_bytes(
    data_dir: &Path,
    raw_bytes: &[u8],
    blur: u8,
) -> Result<(String, Option<String>), String> {
    if raw_bytes.is_empty() {
        return Err("图片文件为空".into());
    }
    if raw_bytes.len() > MAX_IMPORT_BYTES {
        return Err("图片体积过大，请选择 12 MB 以内的图片".into());
    }

    let decoded = image::load_from_memory(raw_bytes)
        .map_err(|e| format!("无法解析所选图片（支持 JPG / PNG / WebP / BMP）：{}", e))?;
    if decoded.width() == 0 || decoded.height() == 0 {
        return Err("图片尺寸无效".into());
    }

    let sharp = if decoded.width() > MAX_SHARP_WIDTH || decoded.height() > MAX_SHARP_HEIGHT {
        decoded.resize(MAX_SHARP_WIDTH, MAX_SHARP_HEIGHT, FilterType::Triangle)
    } else {
        decoded
    };

    let bg_dir = backgrounds_dir(data_dir);
    std::fs::create_dir_all(&bg_dir).map_err(|e| format!("创建背景目录失败：{}", e))?;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let sharp_path = bg_dir.join(format!("bg-{}.jpg", ts));
    let sharp_bytes = encode_jpeg(&sharp, 90)?;
    write_atomic(&sharp_path, &sharp_bytes)?;

    let blur_clamped = blur.min(100);
    let blurred_path = if blur_clamped > 0 {
        let target = blurred_file_for(&sharp_path, blur_clamped);
        let blurred_img = build_blurred_image(&sharp, blur_clamped);
        let blurred_bytes = encode_jpeg(&blurred_img, 86)?;
        write_atomic(&target, &blurred_bytes)?;
        Some(target)
    } else {
        None
    };

    if let Some(ref bp) = blurred_path {
        prune_background_files(&bg_dir, &[sharp_path.as_path(), bp.as_path()]);
    } else {
        prune_background_files(&bg_dir, &[sharp_path.as_path()]);
    }

    Ok((
        sharp_path.to_string_lossy().into_owned(),
        blurred_path.map(|p| p.to_string_lossy().into_owned()),
    ))
}

/// 根据已有清晰背景图与目标模糊等级，按需生成或复用预模糊图，并清理其他档位的过期模糊图。
/// 必须在阻塞线程池（`spawn_blocking`）中调用。
pub fn ensure_blurred_variant(
    data_dir: &Path,
    sharp_path_str: &str,
    blur: u8,
) -> Result<Option<String>, String> {
    let bg_dir = backgrounds_dir(data_dir);
    let Some(sharp_path) = resolve_managed_file(&bg_dir, &Some(sharp_path_str.to_string())) else {
        return Ok(None);
    };
    let blur_clamped = blur.min(100);
    if blur_clamped == 0 {
        prune_background_files(&bg_dir, &[sharp_path.as_path()]);
        return Ok(None);
    }

    let target = blurred_file_for(&sharp_path, blur_clamped);
    if !target.is_file() {
        let img = image::open(&sharp_path).map_err(|e| format!("读取背景图片失败：{}", e))?;
        let blurred_img = build_blurred_image(&img, blur_clamped);
        let bytes = encode_jpeg(&blurred_img, 86)?;
        write_atomic(&target, &bytes)?;
    }

    prune_background_files(&bg_dir, &[sharp_path.as_path(), target.as_path()]);
    Ok(Some(target.to_string_lossy().into_owned()))
}

/// 清除所有已导入的自定义背景图文件
pub fn clear_all_images(data_dir: &Path) {
    let bg_dir = backgrounds_dir(data_dir);
    prune_background_files(&bg_dir, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn make_test_png(width: u32, height: u32) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([((x * 3) % 255) as u8, ((y * 5) % 255) as u8, 140])
        });
        let mut cursor = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        cursor.into_inner()
    }

    #[test]
    fn sanitize_config_clamps_and_normalizes_all_fields() {
        let cfg = sanitize_config(CustomBackgroundConfig {
            mode: "IMAGE".into(),
            preset_id: "".into(),
            color: "abc".into(),
            color_secondary: "not-a-color".into(),
            gradient_angle: 495,
            image_path: None,
            blurred_path: None,
            fit: "CONTAIN".into(),
            blur: 180,
            overlay: 120,
            surface_opacity: 5,
            apply_to_lyrics: true,
        });
        assert_eq!(cfg.mode, "image");
        assert_eq!(cfg.preset_id, "nebula");
        assert_eq!(cfg.color, "#aabbcc");
        assert_eq!(cfg.color_secondary, "");
        assert_eq!(cfg.gradient_angle, 135);
        assert_eq!(cfg.fit, "contain");
        assert_eq!(cfg.blur, 100);
        assert_eq!(cfg.overlay, 90);
        assert_eq!(cfg.surface_opacity, 20);
        assert!(cfg.apply_to_lyrics);
    }

    #[test]
    fn import_blur_and_clear_lifecycle_keeps_directory_clean() {
        let root = std::env::temp_dir().join(format!(
            "rm_custom_bg_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();

        let png = make_test_png(320, 200);
        let (sharp, blurred) = import_image_bytes(&root, &png, 40).unwrap();
        assert!(Path::new(&sharp).is_file());
        let blur_path = blurred.expect("blur > 0 应生成预模糊图");
        assert!(Path::new(&blur_path).is_file());

        // 切换模糊等级：应生成新模糊图并清理旧模糊图
        let blur_path_2 = ensure_blurred_variant(&root, &sharp, 80)
            .unwrap()
            .expect("新模糊等级应生成模糊图");
        assert_ne!(blur_path, blur_path_2);
        assert!(!Path::new(&blur_path).exists());
        assert!(Path::new(&blur_path_2).is_file());

        // 模糊归零：应清理模糊图但保留原图
        assert!(ensure_blurred_variant(&root, &sharp, 0).unwrap().is_none());
        assert!(!Path::new(&blur_path_2).exists());
        assert!(Path::new(&sharp).is_file());

        // 清空背景图：目录内所有文件均被移除
        clear_all_images(&root);
        assert!(!Path::new(&sharp).exists());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn import_rejects_corrupted_or_empty_payload() {
        let root = std::env::temp_dir().join(format!("rm_custom_bg_err_{}", std::process::id()));
        assert!(import_image_bytes(&root, &[], 0).is_err());
        assert!(import_image_bytes(&root, b"not-an-image", 0).is_err());
        assert!(import_image_from_base64(&root, "!!!invalid-base64!!!", 0).is_err());
        std::fs::remove_dir_all(&root).ok();
    }
}
