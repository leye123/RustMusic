//! 实时音频频谱可视化（FFT 分析 + 节奏响应）。
//!
//! 音频回调只负责把 PCM 写进无锁采样环；FFT、频段聚合、平滑与节奏检测
//! 全部在这条独立线程里完成，绝不阻塞音频输出。
pub mod analyzer;
pub mod fft;
pub mod frequency;
pub mod models;
pub mod rhythm;
pub mod smoothing;
