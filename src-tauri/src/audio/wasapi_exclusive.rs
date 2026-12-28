//! Windows 原生 WASAPI 独占模式（Exclusive Mode）事件驱动音频输出流。
//!
//! 为什么单独实现而不通过 `cpal`：
//! 实测 `cpal 0.18.2` 内部硬编码了 `AUDCLNT_SHAREMODE_SHARED`，不支持硬件独占直通。
//! 这里复用项目已锁定的 `windows 0.62`（`Win32_Media_Audio` / `Win32_Media_KernelStreaming`），
//! 直接通过 COM `IMMDevice` → `IAudioClient::Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, EVENTCALLBACK)`
//! → `IAudioRenderClient` 建立低延迟硬件时钟直通流：
//! - 绕过 Windows 系统混音器（KMixer / Audio Engine）的强制二次重采样与限幅；
//! - 自动按 `F32 → I32 → I24(32位容器) → I24(紧凑24位) → I16(含 TPDF 三角抖动)` 顺序协商硬件原生位深；
//! - 专门处理 Realtek / Intel HDAudio 驱动经典的 `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED (0x88890019)` 缓冲区对齐要求；
//! - 若设备正被其他程序独占或系统设置禁用了独占控制，立即返回清晰的中文诊断原因供上层平滑回退共享模式。

#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use windows::core::{GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, SetEvent,
    WaitForSingleObject,
};

const AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED: HRESULT = HRESULT(0x8889_0019_u32 as i32);
const AUDCLNT_E_DEVICE_IN_USE: HRESULT = HRESULT(0x8889_000A_u32 as i32);
const AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED: HRESULT = HRESULT(0x8889_000E_u32 as i32);
const AUDCLNT_E_UNSUPPORTED_FORMAT: HRESULT = HRESULT(0x8889_0008_u32 as i32);
const AUDCLNT_E_DEVICE_INVALIDATED: HRESULT = HRESULT(0x8889_0004_u32 as i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExclusiveSamplePacking {
    Float32,
    Pcm32,
    Pcm24In32,
    Pcm24Packed,
    Pcm16,
}

impl ExclusiveSamplePacking {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Float32 => "32-bit Float (Exclusive)",
            Self::Pcm32 => "32-bit PCM (Exclusive)",
            Self::Pcm24In32 => "24-bit PCM [32-bit aligned] (Exclusive)",
            Self::Pcm24Packed => "24-bit PCM (Exclusive)",
            Self::Pcm16 => "16-bit PCM [TPDF Dithered] (Exclusive)",
        }
    }

    pub const fn container_bits(self) -> u16 {
        match self {
            Self::Float32 | Self::Pcm32 | Self::Pcm24In32 => 32,
            Self::Pcm24Packed => 24,
            Self::Pcm16 => 16,
        }
    }

    pub const fn valid_bits(self) -> u16 {
        match self {
            Self::Float32 | Self::Pcm32 => 32,
            Self::Pcm24In32 | Self::Pcm24Packed => 24,
            Self::Pcm16 => 16,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExclusiveStreamInfo {
    pub device_id: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub packing: ExclusiveSamplePacking,
    pub buffer_frames: u32,
}

/// 活动中的 WASAPI 独占输出流句柄（Drop 时自动通知渲染线程安全释放硬件独占锁）。
pub struct WasapiExclusiveStream {
    stop: Arc<AtomicBool>,
    wake_event_raw: usize,
    join: Option<std::thread::JoinHandle<()>>,
    pub info: ExclusiveStreamInfo,
}

impl Drop for WasapiExclusiveStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.wake_event_raw != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(self.wake_event_raw as *mut core::ffi::c_void));
            }
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

struct ComGuard;
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn build_wave_format(
    sample_rate: u32,
    channels: u16,
    packing: ExclusiveSamplePacking,
) -> WAVEFORMATEXTENSIBLE {
    let container_bytes = (packing.container_bits() / 8) as u32;
    let block_align = channels as u32 * container_bytes;
    let avg_bytes = sample_rate * block_align;
    let channel_mask = match channels {
        1 => 0x4,                  // SPEAKER_FRONT_CENTER
        2 => 0x3,                  // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
        4 => 0x33,                 // Quad
        6 => 0x3F,                 // 5.1 Surround
        8 => 0x63F,                // 7.1 Surround
        _ => (1u32 << channels) - 1,
    };
    let sub_format: GUID = match packing {
        ExclusiveSamplePacking::Float32 => KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        _ => KSDATAFORMAT_SUBTYPE_PCM,
    };

    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: avg_bytes,
            nBlockAlign: block_align as u16,
            wBitsPerSample: packing.container_bits(),
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: packing.valid_bits(),
        },
        dwChannelMask: channel_mask,
        SubFormat: sub_format,
    }
}

fn friendly_hresult_error(hr: HRESULT) -> String {
    if hr == AUDCLNT_E_DEVICE_IN_USE {
        "音频设备正被其他程序占用，无法建立 WASAPI 独占连接（请先关闭占用声卡的浏览器/播放器，或切回 WASAPI 共享模式）".to_string()
    } else if hr == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
        "Windows 声音设置已禁止该设备使用独占模式（可在系统声音控制面板 → 设备属性 → 高级中勾选「允许应用程序独占控制该设备」）".to_string()
    } else if hr == AUDCLNT_E_UNSUPPORTED_FORMAT {
        "声卡硬件不支持所请求的独占采样率或位深格式".to_string()
    } else {
        format!("WASAPI 独占初始化失败 (HRESULT 0x{:08X})", hr.0 as u32)
    }
}

unsafe fn resolve_imm_device(
    enumerator: &IMMDeviceEnumerator,
    cpal_device_id: Option<&str>,
) -> Result<(IMMDevice, String), String> {
    if let Some(raw_id) = cpal_device_id.filter(|s| !s.trim().is_empty()) {
        let endpoint = raw_id.strip_prefix("wasapi:").unwrap_or(raw_id);
        let wide: Vec<u16> = endpoint.encode_utf16().chain(std::iter::once(0)).collect();
        if let Ok(dev) = enumerator.GetDevice(PCWSTR(wide.as_ptr())) {
            return Ok((dev, format!("wasapi:{}", endpoint)));
        }
    }
    let dev = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .map_err(|e| format!("未找到默认 WASAPI 输出端点：{}", e))?;
    let ep_id = dev
        .GetId()
        .ok()
        .and_then(|p| p.to_string().ok())
        .map(|s| format!("wasapi:{}", s))
        .unwrap_or_default();
    Ok((dev, ep_id))
}

/// 探测指定设备在 WASAPI 独占模式下原生支持的采样率列表
pub fn probe_exclusive_rates(cpal_device_id: Option<&str>) -> Vec<u32> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _guard = if hr.is_ok() { Some(ComGuard) } else { None };
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        let Ok((device, _)) = resolve_imm_device(&enumerator, cpal_device_id) else {
            return Vec::new();
        };
        let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
            return Vec::new();
        };

        let mut supported = Vec::new();
        let packings = [
            ExclusiveSamplePacking::Float32,
            ExclusiveSamplePacking::Pcm24In32,
            ExclusiveSamplePacking::Pcm32,
            ExclusiveSamplePacking::Pcm24Packed,
            ExclusiveSamplePacking::Pcm16,
        ];
        for &rate in &[44_100u32, 48_000, 88_200, 96_000, 176_400, 192_000] {
            let ok = packings.iter().any(|&p| {
                let wf = build_wave_format(rate, 2, p);
                client
                    .IsFormatSupported(
                        AUDCLNT_SHAREMODE_EXCLUSIVE,
                        &wf.Format as *const WAVEFORMATEX,
                        None,
                    )
                    .is_ok()
            });
            if ok {
                supported.push(rate);
            }
        }
        supported
    }
}

/// 启动 WASAPI 独占事件驱动输出流。
///
/// `render_f32` 在具有 MMCSS `"Pro Audio"` 实时优先级的独立音频线程中周期调用，
/// 输入为长度 `frames * channels` 的交错 `f32` 切片。
pub fn start_exclusive_stream<F, E>(
    cpal_device_id: Option<String>,
    preferred_rate: Option<u32>,
    mut render_f32: F,
    mut on_fatal_error: E,
) -> Result<WasapiExclusiveStream, String>
where
    F: FnMut(&mut [f32]) + Send + 'static,
    E: FnMut(String) + Send + 'static,
{
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(ExclusiveStreamInfo, usize), String>>(1);

    let join = std::thread::Builder::new()
        .name("rustmusic-wasapi-excl".into())
        .spawn(move || unsafe {
            let hr_com = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _com_guard = if hr_com.is_ok() { Some(ComGuard) } else { None };

            let init_res: Result<(IMMDevice, IAudioClient, HandleGuard, ExclusiveStreamInfo, WAVEFORMATEXTENSIBLE), String> = (|| {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                        .map_err(|e| format!("创建 MMDeviceEnumerator 失败：{}", e))?;
                let (device, resolved_id) =
                    resolve_imm_device(&enumerator, cpal_device_id.as_deref())?;
                let mut client: IAudioClient = device
                    .Activate(CLSCTX_ALL, None)
                    .map_err(|e| format!("激活 IAudioClient 失败：{}", e))?;

                // 构建候选采样率优先级：用户请求率优先，随后常见母带与标准采样率
                let mut candidate_rates = Vec::with_capacity(7);
                if let Some(r) = preferred_rate.filter(|&r| r >= 8_000) {
                    candidate_rates.push(r);
                }
                for &r in &[48_000u32, 44_100, 96_000, 88_200, 192_000, 176_400] {
                    if !candidate_rates.contains(&r) {
                        candidate_rates.push(r);
                    }
                }

                let packings = [
                    ExclusiveSamplePacking::Float32,
                    ExclusiveSamplePacking::Pcm24In32,
                    ExclusiveSamplePacking::Pcm32,
                    ExclusiveSamplePacking::Pcm24Packed,
                    ExclusiveSamplePacking::Pcm16,
                ];

                let mut chosen: Option<(u32, u16, ExclusiveSamplePacking, WAVEFORMATEXTENSIBLE)> = None;
                'outer: for &rate in &candidate_rates {
                    for &ch in &[2u16, 1u16] {
                        for &pack in &packings {
                            let wf = build_wave_format(rate, ch, pack);
                            if client
                                .IsFormatSupported(
                                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                                    &wf.Format as *const WAVEFORMATEX,
                                    None,
                                )
                                .is_ok()
                            {
                                chosen = Some((rate, ch, pack, wf));
                                break 'outer;
                            }
                        }
                    }
                }

                let Some((rate, channels, packing, wf)) = chosen else {
                    return Err("声卡拒绝了所有标准 WASAPI 独占格式（请检查系统声音设置是否允许独占模式，或设备是否被其他软件占用）".to_string());
                };

                let mut default_period = 0i64;
                let mut min_period = 0i64;
                let _ = client.GetDevicePeriod(Some(&mut default_period), Some(&mut min_period));
                // 默认采用 ~10ms 周期（100,000 hns），既保持极低延迟又防止高负载下爆音欠载
                let mut period_hns = default_period.max(min_period).clamp(50_000, 150_000);
                if period_hns == 0 {
                    period_hns = 100_000;
                }

                let init_call = client.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    period_hns,
                    period_hns,
                    &wf.Format as *const WAVEFORMATEX,
                    None,
                );

                if let Err(err) = init_call {
                    if err.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED {
                        // Intel / Realtek HDAudio 硬件要求缓冲区按 128B DMA 边界对齐：按其返回的帧数重算精确周期并重新 Activate
                        let aligned_frames = client
                            .GetBufferSize()
                            .map_err(|e| friendly_hresult_error(e.code()))?;
                        period_hns =
                            ((10_000_000.0 * aligned_frames as f64 / rate as f64) + 0.5) as i64;
                        client = device
                            .Activate(CLSCTX_ALL, None)
                            .map_err(|e| format!("重激活对齐 IAudioClient 失败：{}", e))?;
                        client
                            .Initialize(
                                AUDCLNT_SHAREMODE_EXCLUSIVE,
                                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                                period_hns,
                                period_hns,
                                &wf.Format as *const WAVEFORMATEX,
                                None,
                            )
                            .map_err(|e| friendly_hresult_error(e.code()))?;
                    } else {
                        return Err(friendly_hresult_error(err.code()));
                    }
                }

                let event = CreateEventW(None, false, false, None)
                    .map_err(|e| format!("创建 WASAPI 事件句柄失败：{}", e))?;
                let event_guard = HandleGuard(event);
                client
                    .SetEventHandle(event)
                    .map_err(|e| format!("绑定 WASAPI 事件句柄失败：{}", e))?;

                let buffer_frames = client
                    .GetBufferSize()
                    .map_err(|e| format!("读取独占缓冲区帧数失败：{}", e))?;

                let info = ExclusiveStreamInfo {
                    device_id: resolved_id,
                    sample_rate: rate,
                    channels,
                    packing,
                    buffer_frames,
                };
                Ok((device, client, event_guard, info, wf))
            })();

            let (_device, client, event_guard, info, wf) = match init_res {
                Ok(ok) => ok,
                Err(msg) => {
                    let _ = ready_tx.send(Err(msg));
                    return;
                }
            };

            let render_client: IAudioRenderClient = match client.GetService() {
                Ok(rc) => rc,
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("获取 IAudioRenderClient 失败：{}", e)));
                    return;
                }
            };

            // 提升线程到 Windows MMCSS "Pro Audio" 硬实时调度级别
            let pro_audio_wide: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
            let mut task_idx = 0u32;
            let mmcss_handle =
                AvSetMmThreadCharacteristicsW(PCWSTR(pro_audio_wide.as_ptr()), &mut task_idx).ok();

            let block_align = wf.Format.nBlockAlign as usize;
            let ch = info.channels as usize;
            let mut f32_scratch = vec![0.0f32; info.buffer_frames as usize * ch];
            // 确定性无锁 PRNG 状态用于 16-bit TPDF 三角抖动，消除低位截断谐波失真
            let mut rng_state = 0x9E37_79B9_u32;

            // 预填充首帧静音以启动硬件 DMA
            if let Ok(ptr) = render_client.GetBuffer(info.buffer_frames) {
                std::ptr::write_bytes(ptr, 0, info.buffer_frames as usize * block_align);
                let _ = render_client.ReleaseBuffer(info.buffer_frames, 0);
            }

            if let Err(e) = client.Start() {
                if let Some(h) = mmcss_handle {
                    let _ = AvRevertMmThreadCharacteristics(h);
                }
                let _ = ready_tx.send(Err(format!("启动 WASAPI 独占硬件流失败：{}", e)));
                return;
            }

            let raw_event = event_guard.0.0 as usize;
            let packing = info.packing;
            let buffer_frames = info.buffer_frames;
            let _ = ready_tx.send(Ok((info, raw_event)));

            // ---- 硬实时事件驱动音频输出主循环 ----
            while !stop_thread.load(Ordering::Acquire) {
                let wait = WaitForSingleObject(event_guard.0, 500);
                if stop_thread.load(Ordering::Acquire) {
                    break;
                }
                if wait != WAIT_OBJECT_0 {
                    continue;
                }

                let dst_ptr = match render_client.GetBuffer(buffer_frames) {
                    Ok(p) => p,
                    Err(e) => {
                        if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                            on_fatal_error("WASAPI 独占音频设备已断开或配置变更".to_string());
                            break;
                        }
                        continue;
                    }
                };

                let sample_count = buffer_frames as usize * ch;
                if f32_scratch.len() != sample_count {
                    f32_scratch.resize(sample_count, 0.0);
                }
                render_f32(&mut f32_scratch);

                pack_samples_to_hardware(
                    &f32_scratch,
                    dst_ptr,
                    packing,
                    &mut rng_state,
                );

                if let Err(e) = render_client.ReleaseBuffer(buffer_frames, 0) {
                    if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                        on_fatal_error("WASAPI 独占音频设备已断开".to_string());
                        break;
                    }
                }
            }

            let _ = client.Stop();
            if let Some(h) = mmcss_handle {
                let _ = AvRevertMmThreadCharacteristics(h);
            }
        })
        .map_err(|e| format!("创建 WASAPI 独占渲染线程失败：{}", e))?;

    match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Ok((info, wake_event_raw))) => Ok(WasapiExclusiveStream {
            stop,
            wake_event_raw,
            join: Some(join),
            info,
        }),
        Ok(Err(msg)) => {
            let _ = join.join();
            Err(msg)
        }
        Err(_) => {
            stop.store(true, Ordering::Release);
            Err("WASAPI 独占硬件握手超时".to_string())
        }
    }
}

#[inline]
fn next_tpdf_dither(state: &mut u32) -> f32 {
    // 两次 xorshift32 均匀分布相减生成 [-1.0, 1.0] 三角概率密度函数（TPDF）抖动噪声
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    let r1 = (x as f32) / (u32::MAX as f32);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    let r2 = (x as f32) / (u32::MAX as f32);
    r1 - r2
}

unsafe fn pack_samples_to_hardware(
    src: &[f32],
    dst_bytes: *mut u8,
    packing: ExclusiveSamplePacking,
    rng: &mut u32,
) {
    match packing {
        ExclusiveSamplePacking::Float32 => {
            let dst = std::slice::from_raw_parts_mut(dst_bytes as *mut f32, src.len());
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                *d = s.clamp(-1.0, 1.0);
            }
        }
        ExclusiveSamplePacking::Pcm32 => {
            let dst = std::slice::from_raw_parts_mut(dst_bytes as *mut i32, src.len());
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                let scaled = (s.clamp(-1.0, 1.0) as f64) * 2_147_483_647.0;
                *d = scaled.round() as i32;
            }
        }
        ExclusiveSamplePacking::Pcm24In32 => {
            // 高 24 位有效（左移 8 位对齐至 32-bit MSB，符合 WAVEFORMATEXTENSIBLE 标准）
            let dst = std::slice::from_raw_parts_mut(dst_bytes as *mut i32, src.len());
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                let v24 = ((s.clamp(-1.0, 1.0) as f64) * 8_388_607.0).round() as i32;
                *d = v24.clamp(-8_388_608, 8_388_607) << 8;
            }
        }
        ExclusiveSamplePacking::Pcm24Packed => {
            let dst = std::slice::from_raw_parts_mut(dst_bytes, src.len() * 3);
            for (i, &s) in src.iter().enumerate() {
                let v24 = ((s.clamp(-1.0, 1.0) as f64) * 8_388_607.0)
                    .round()
                    .clamp(-8_388_608.0, 8_388_607.0) as i32;
                let bytes = v24.to_le_bytes();
                dst[i * 3] = bytes[0];
                dst[i * 3 + 1] = bytes[1];
                dst[i * 3 + 2] = bytes[2];
            }
        }
        ExclusiveSamplePacking::Pcm16 => {
            let dst = std::slice::from_raw_parts_mut(dst_bytes as *mut i16, src.len());
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                let dither = next_tpdf_dither(rng);
                let v16 = (s.clamp(-1.0, 1.0) * 32_767.0 + dither)
                    .round()
                    .clamp(-32_768.0, 32_767.0) as i16;
                *d = v16;
            }
        }
    }
}
