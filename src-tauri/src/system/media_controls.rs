//! Windows 系统媒体传输控件（SMTC / SystemMediaTransportControls）。
//!
//! 让 RustMusic 出现在 Windows 媒体控制浮层、锁屏与蓝牙耳机按键中：
//! - 通过 `ISystemMediaTransportControlsInterop::GetForWindow` 绑定主窗口；
//! - 同步歌曲信息、专辑封面、播放状态与时间轴；
//! - 按钮与进度拖动事件全部转成 `SystemCommand` 交给播放控制器；
//! - 所有 WinRT 调用都在 UI（STA）线程执行，绝不在音频回调线程触碰 WinRT；
//! - 退出时按 token 反注册事件，避免悬挂回调。

use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use windows::core::{factory, HSTRING};
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

use crate::system::events::{dispatch, SystemCommand};

/// SMTC 对象 + 事件令牌。WinRT 对象非 Send，但只在 UI 线程使用，
/// 这里的 unsafe impl 仅为放进全局槽（所有访问都经 run_on_main_thread）。
struct Controls {
    smtc: SystemMediaTransportControls,
    button_token: i64,
    position_token: i64,
}

unsafe impl Send for Controls {}
unsafe impl Sync for Controls {}

static CONTROLS: Mutex<Option<Controls>> = Mutex::new(None);

/// 初始化（必须在主线程调用）。失败时仅记录日志，不影响播放。
pub fn init(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else { return };
    let Ok(hwnd) = window.hwnd() else {
        eprintln!("[smtc] 无法获取主窗口 HWND，跳过系统媒体控制");
        return;
    };

    unsafe {
        // UI 线程通常已 STA；重复初始化无害
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let result = unsafe { create(app, hwnd) };
    match result {
        Ok(controls) => {
            if let Ok(mut slot) = CONTROLS.lock() {
                *slot = Some(controls);
            }
            eprintln!("[smtc] 系统媒体控制已启用");
        }
        Err(e) => eprintln!("[smtc] 初始化失败（系统媒体控制不可用）: {}", e),
    }
}

unsafe fn create(
    app: &AppHandle,
    hwnd: windows::Win32::Foundation::HWND,
) -> windows::core::Result<Controls> {
    let interop: ISystemMediaTransportControlsInterop =
        factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
    let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };

    smtc.SetIsEnabled(true)?;
    smtc.SetIsPlayEnabled(true)?;
    smtc.SetIsPauseEnabled(true)?;
    smtc.SetIsPreviousEnabled(false)?;
    smtc.SetIsNextEnabled(false)?;
    smtc.SetPlaybackStatus(MediaPlaybackStatus::Stopped)?;

    let app_buttons = app.clone();
    let button_handler = TypedEventHandler::new(
        move |_sender: windows::core::Ref<'_, SystemMediaTransportControls>,
              args: windows::core::Ref<'_, windows::Media::SystemMediaTransportControlsButtonPressedEventArgs>| {
            let Some(args) = args.as_ref() else { return Ok(()) };
            let Ok(button) = args.Button() else { return Ok(()) };
            let code = button.0;
            if code == SystemMediaTransportControlsButton::Play.0 {
                dispatch(&app_buttons, SystemCommand::Play);
            } else if code == SystemMediaTransportControlsButton::Pause.0 {
                dispatch(&app_buttons, SystemCommand::Pause);
            } else if code == SystemMediaTransportControlsButton::Next.0 {
                dispatch(&app_buttons, SystemCommand::Next);
            } else if code == SystemMediaTransportControlsButton::Previous.0 {
                dispatch(&app_buttons, SystemCommand::Previous);
            } else if code == SystemMediaTransportControlsButton::Stop.0 {
                dispatch(&app_buttons, SystemCommand::Pause);
            }
            Ok(())
        },
    );

    let app_position = app.clone();
    let position_handler = TypedEventHandler::new(
        move |_sender: windows::core::Ref<'_, SystemMediaTransportControls>,
              args: windows::core::Ref<'_, windows::Media::PlaybackPositionChangeRequestedEventArgs>| {
            let Some(args) = args.as_ref() else { return Ok(()) };
            if let Ok(position) = args.RequestedPlaybackPosition() {
                // TimeSpan 单位是 100ns
                let seconds = position.Duration as f64 / 10_000_000.0;
                dispatch(&app_position, SystemCommand::Seek(seconds));
            }
            Ok(())
        },
    );

    let button_token = smtc.ButtonPressed(&button_handler)?;
    let position_token = match smtc.PlaybackPositionChangeRequested(&position_handler) {
        Ok(token) => token,
        Err(e) => {
            // 部分旧版本系统没有该事件：保留按钮控制即可
            eprintln!("[smtc] 注册进度事件失败: {}", e);
            0
        }
    };

    Ok(Controls {
        smtc,
        button_token,
        position_token,
    })
}

/// 同步歌曲信息与封面（ui 线程调用）。`cover_path` 必须是已存在的缓存文件。
pub fn update_metadata(title: &str, artist: &str, album: &str, cover_path: Option<&std::path::Path>) {
    let guard = match CONTROLS.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(controls) = guard.as_ref() else { return };

    let result = (|| -> windows::core::Result<()> {
        let updater = controls.smtc.DisplayUpdater()?;
        updater.SetType(MediaPlaybackType::Music)?;
        let music = updater.MusicProperties()?;
        music.SetTitle(&HSTRING::from(title))?;
        music.SetArtist(&HSTRING::from(artist))?;
        music.SetAlbumArtist(&HSTRING::from(artist))?;
        music.SetAlbumTitle(&HSTRING::from(album))?;

        match cover_path.and_then(file_uri) {
            Some(uri) => {
                if let Ok(uri) = Uri::CreateUri(&HSTRING::from(uri)) {
                    if let Ok(stream) = RandomAccessStreamReference::CreateFromUri(&uri) {
                        updater.SetThumbnail(&stream)?;
                    }
                }
            }
            // 没有封面时显式清空，避免沿用上一首的封面
            None => {
                let _ = updater.SetThumbnail(None::<&RandomAccessStreamReference>);
            }
        }
        updater.Update()
    })();

    if let Err(e) = result {
        eprintln!("[smtc] 更新歌曲信息失败: {}", e);
    }
}

/// 同步播放状态与按钮可用性
pub fn update_playback(playing: bool, has_queue: bool) {
    let guard = match CONTROLS.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(controls) = guard.as_ref() else { return };
    let status = if playing {
        MediaPlaybackStatus::Playing
    } else {
        MediaPlaybackStatus::Paused
    };
    let _ = controls.smtc.SetPlaybackStatus(status);
    let _ = controls.smtc.SetIsPlayEnabled(has_queue && !playing);
    let _ = controls.smtc.SetIsPauseEnabled(has_queue && playing);
    let _ = controls.smtc.SetIsPreviousEnabled(has_queue);
    let _ = controls.smtc.SetIsNextEnabled(has_queue);
    let _ = controls.smtc.SetPlaybackRate(1.0);
}

/// 同步时间轴（StartTime / EndTime / Position）
pub fn update_timeline(position_ms: u64, duration_ms: u64) {
    let guard = match CONTROLS.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(controls) = guard.as_ref() else { return };

    let result = (|| -> windows::core::Result<()> {
        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        timeline.SetStartTime(TimeSpan { Duration: 0 })?;
        timeline.SetMinSeekTime(TimeSpan { Duration: 0 })?;
        let end = TimeSpan {
            Duration: (duration_ms.min(i64::MAX as u64 / 10_000) * 10_000) as i64,
        };
        timeline.SetEndTime(end)?;
        timeline.SetMaxSeekTime(end)?;
        let position = TimeSpan {
            Duration: (position_ms.min(duration_ms) * 10_000) as i64,
        };
        timeline.SetPosition(position)?;
        controls.smtc.UpdateTimelineProperties(&timeline)
    })();

    if let Err(e) = result {
        eprintln!("[smtc] 更新时间轴失败: {}", e);
    }
}

/// 停止时回到 Stopped（例如队列清空）
pub fn update_stopped() {
    let guard = match CONTROLS.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(controls) = guard.as_ref() else { return };
    let _ = controls.smtc.SetPlaybackStatus(MediaPlaybackStatus::Stopped);
    let _ = controls.smtc.SetIsPlayEnabled(false);
    let _ = controls.smtc.SetIsPauseEnabled(false);
    let _ = controls.smtc.SetIsPreviousEnabled(false);
    let _ = controls.smtc.SetIsNextEnabled(false);
}

/// 反注册事件并释放对象
pub fn shutdown() {
    let controls = CONTROLS.lock().ok().and_then(|mut g| g.take());
    if let Some(controls) = controls {
        let _ = controls.smtc.RemoveButtonPressed(controls.button_token);
        if controls.position_token != 0 {
            let _ = controls
                .smtc
                .RemovePlaybackPositionChangeRequested(controls.position_token);
        }
        let _ = controls.smtc.SetIsEnabled(false);
    }
}

/// 本地缓存封面 -> file:/// URI（缓存文件名为 id/hash，不含需要转义的字符）
fn file_uri(path: &std::path::Path) -> Option<String> {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.is_empty() {
        return None;
    }
    if text.starts_with("//") {
        Some(format!("file:{}", text))
    } else if text.starts_with('/') {
        Some(format!("file://{}", text))
    } else {
        Some(format!("file:///{}", text))
    }
}

#[cfg(test)]
mod tests {
    use super::file_uri;

    #[test]
    fn cover_path_becomes_file_uri() {
        assert_eq!(
            file_uri(std::path::Path::new("C:/Users/a/AppData/Roaming/x/covers/12.jpg")).as_deref(),
            Some("file:///C:/Users/a/AppData/Roaming/x/covers/12.jpg")
        );
        assert_eq!(
            file_uri(std::path::Path::new(r"C:\music\covers\8.jpg")).as_deref(),
            Some("file:///C:/music/covers/8.jpg")
        );
    }
}
