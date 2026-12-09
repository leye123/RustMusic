//! 视觉体验命令：专辑氛围（配色 + 预处理模糊封面）。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use tauri::State;

use crate::state::AppState;
use crate::visual::palette::{self, AlbumVisual};

/// 按封面路径缓存：同一张封面只处理一次（不同歌曲可能共用封面）。
static VISUAL_CACHE: OnceLock<Mutex<HashMap<String, AlbumVisual>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, AlbumVisual>> {
    VISUAL_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 当前歌曲的专辑氛围：配色 + 预处理好的模糊封面。
///
/// 提取配色与生成模糊图都是纯 CPU 计算，放在阻塞线程池里跑，不占 UI 主线程；
/// 结果按封面路径缓存，重复请求直接命中。
/// 封面缺失时返回兜底配色，前端不需要区分「没有封面」和「处理失败」。
#[tauri::command]
pub async fn get_album_visual(state: State<'_, AppState>, song_id: i64) -> Result<AlbumVisual, String> {
    let cover = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        crate::database::repositories::song_repo::get_by_ids(&conn, &[song_id])
            .map_err(|e| e.to_string())?
            .into_iter()
            .find_map(|s| s.cover_path)
    };

    let Some(path) = cover else {
        return Ok(AlbumVisual::fallback());
    };

    if let Ok(guard) = cache().lock() {
        if let Some(hit) = guard.get(&path) {
            return Ok(hit.clone());
        }
    }

    let p = path.clone();
    let built = tauri::async_runtime::spawn_blocking(move || palette::build(std::path::Path::new(&p)))
        .await
        .map_err(|e| format!("处理封面失败：{}", e))?;

    let visual = built.unwrap_or_else(|e| {
        eprintln!("[visual] 封面处理失败（{}）：{}", path, e);
        AlbumVisual::fallback()
    });

    if let Ok(mut guard) = cache().lock() {
        guard.insert(path, visual.clone());
    }
    Ok(visual)
}
