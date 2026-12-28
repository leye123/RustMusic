import { invoke } from '@tauri-apps/api/core';

// ==================== 1. 多段参数 / 图形均衡器 ====================

export type EqFilterType = 'peaking' | 'lowShelf' | 'highShelf' | 'lowPass' | 'highPass' | 'notch';
export type EqBandChannel = 'stereo' | 'left' | 'right';
export type EqMode = 'graphic5' | 'graphic10' | 'graphic15' | 'graphic31' | 'parametric';

export interface EqBand {
  freq: number;
  gain: number;
  q: number;
  enabled: boolean;
  filterType: EqFilterType;
  channel: EqBandChannel;
}

export interface FullEqSettings {
  enabled: boolean;
  mode: EqMode;
  autoGain: boolean;
  preampDb: number;
  gains: number[];
  bands: EqBand[];
}

export interface EqFrequencyResponse {
  sampleRate: number;
  preampDb: number;
  autoCompensationDb: number;
  freqsHz: number[];
  leftDb: number[];
  rightDb: number[];
}

// ==================== 2. 模块化 DSP 音效链与音效预设 ====================

export type EffectId =
  | 'bassBoost'
  | 'loudnessCompensation'
  | 'stereoWidener'
  | 'crossfeed'
  | 'virtualSurround'
  | 'compressor'
  | 'convolution'
  | 'reverb'
  | 'limiter';

export type ConvolutionModel = 'studioRoom' | 'concertHall' | 'warmTube' | 'acousticBody' | 'customWav';

export interface EffectsChainSettings {
  masterEnabled: boolean;
  order: EffectId[];
  bassBoost: { enabled: boolean; freqHz: number; gainDb: number; q: number };
  loudness: { enabled: boolean; amount: number };
  stereoWidener: { enabled: boolean; width: number; bassMonoHz: number };
  crossfeed: { enabled: boolean; cutoffHz: number; feedDb: number };
  virtualSurround: { enabled: boolean; depth: number; roomWidth: number };
  compressor: {
    enabled: boolean;
    thresholdDb: number;
    ratio: number;
    attackMs: number;
    releaseMs: number;
    kneeDb: number;
    makeupDb: number;
  };
  convolution: { enabled: boolean; model: ConvolutionModel; mix: number; customIrPath: string | null };
  reverb: { enabled: boolean; roomSize: number; damping: number; wet: number; dry: number; width: number };
  limiter: { enabled: boolean; ceilingDb: number; lookaheadMs: number; releaseMs: number };
}

export interface EffectDescriptor {
  id: EffectId;
  label: string;
  note: string;
  latencyFrames: number;
  latencyMs: number;
}

export interface AudioPreset {
  id: string;
  name: string;
  description: string;
  builtin: boolean;
  eq: FullEqSettings;
  effects: EffectsChainSettings;
}

export interface AudioPresetStore {
  schemaVersion: number;
  activePresetId: string | null;
  customPresets: AudioPreset[];
  deviceBindings: Record<string, string>;
  songBindings: Record<string, string>;
}

export interface PresetCatalogResponse {
  presets: AudioPreset[];
  store: AudioPresetStore;
}

// ==================== 3. ReplayGain 与 EBU R128 响度标准化 ====================

export type RgMode = 'off' | 'track' | 'album';

export interface ReplayGainSettings {
  mode: RgMode;
  targetLufs: number;
  preampDb: number;
  fallbackPreampDb: number;
  preventClipping: boolean;
  maxBoostDb: number;
}

export interface TrackLoudnessMeta {
  source: string;
  trackGainDb: number | null;
  trackPeak: number | null;
  albumGainDb: number | null;
  albumPeak: number | null;
  integratedLufs: number | null;
  loudnessRangeLu: number | null;
}

export interface CachedLoudnessRow {
  filePath: string;
  songId: number | null;
  album: string;
  artist: string;
  integratedLufs: number;
  loudnessRangeLu: number;
  samplePeak: number;
  truePeak: number;
  truePeakDbtp: number;
  trackGainDb: number;
  albumLufs: number | null;
  albumPeak: number | null;
  albumGainDb: number | null;
  durationMs: number;
  analyzedAt: number;
}

export interface SongLoudnessDetail {
  songId: number;
  title: string;
  artist: string;
  album: string;
  embeddedTag: TrackLoudnessMeta | null;
  cachedScan: CachedLoudnessRow | null;
}

export interface AlbumLoudnessReport {
  album: string;
  artist: string;
  trackCount: number;
  albumLufs: number | null;
  albumGainDb: number | null;
  albumPeak: number | null;
  tracks: CachedLoudnessRow[];
}

export interface LoudnessScanProgress {
  done: number;
  total: number;
  analyzed: number;
  skipped: number;
  failed: number;
  currentTitle: string;
  finished: boolean;
}

// ==================== 4. 淡入淡出、Crossfade 与 Gapless ====================

export type FadeCurve = 'linear' | 'equalPower' | 'exponential' | 'logarithmic';

export interface PlaybackTransitionSettings {
  gaplessEnabled: boolean;
  crossfadeEnabled: boolean;
  crossfadeMs: number;
  crossfadeCurve: FadeCurve;
  crossfadeOnManualSkip: boolean;
  manualCrossfadeMs: number;
  fadeEnabled: boolean;
  fadeCurve: FadeCurve;
  trackStartFadeInMs: number;
  trackEndFadeOutMs: number;
  pauseFadeOutMs: number;
  resumeFadeInMs: number;
  stopFadeOutMs: number;
}

// ==================== 5. 声道平衡与多声道混音 ====================

export type ChannelOutputMode = 'stereo' | 'mono' | 'leftOnly' | 'rightOnly' | 'swapLr';
export type DownmixMode = 'ituBs775' | 'cinemaFold' | 'customMatrix';

export interface ChannelSettings {
  enabled: boolean;
  balance: number;
  mode: ChannelOutputMode;
  muteLeft: boolean;
  muteRight: boolean;
  gainLeftDb: number;
  gainRightDb: number;
  downmixMode: DownmixMode;
  centerMixDb: number;
  surroundMixDb: number;
  lfeMixDb: number;
  normalizeDownmix: boolean;
  customLeft: number[];
  customRight: number[];
}

// ==================== 6. 频谱分析器配置 ====================

export type FftWindowType = 'hann' | 'hamming' | 'blackman' | 'blackmanHarris';

export interface SpectrumAnalyzerConfig {
  fftSize: number;
  window: FftWindowType;
  minFreqHz: number;
  maxFreqHz: number;
  sensitivity: number;
  smoothing: number;
  dynamicRangeDb: number;
  fps: number;
  displayMode: string;
  primaryColor: string;
  secondaryColor: string;
  bgOpacity: number;
}

// ==================== 7. 重采样、输出设备、输出模式与信号链路状态 ====================

export type AudioOutputMode = 'shared' | 'wasapiExclusive';
export type ResampleQuality = 'fastLinear' | 'balanced32' | 'high64' | 'ultra128';

export interface RichOutputDevice {
  id: string;
  name: string;
  isDefault: boolean;
  deviceType: string;
  interfaceType: string;
  defaultSampleRate: number;
  maxChannels: number;
  supportedSampleRates: number[];
  supportedFormats: string[];
  status: string;
}

export interface OutputSettings {
  deviceId: string;
  outputMode: AudioOutputMode;
  targetSampleRate: number;
  resampleQuality: ResampleQuality;
}

export interface PlatformBackendCapability {
  id: string;
  name: string;
  supported: boolean;
  reason: string;
}

export interface TelemetrySnapshot {
  rmsLeft: number;
  rmsRight: number;
  peakLeft: number;
  peakRight: number;
  clippedSamples: number;
  clippingActive: boolean;
  callbackProcessUs: number;
  realtimeCpuPct: number;
  chainLatencyFrames: number;
  lastBufferFrames: number;
}

export interface AudioPipelineStatus {
  sourceCodec: string;
  sourceSampleRate: number;
  sourceBitsPerSample: number;
  sourceChannels: number;
  sourceChannelLayout: string;
  gaplessEncoderDelay: number;
  gaplessEncoderPadding: number;

  replaygainMode: string;
  replaygainAppliedDb: number;
  replaygainSource: string;
  eqEnabled: boolean;
  eqMode: string;
  eqBandCount: number;
  activeEffects: string[];
  channelMode: string;
  channelDownmixed: boolean;
  resamplingActive: boolean;
  resampleQuality: string;
  gaplessEnabled: boolean;
  crossfadeEnabled: boolean;
  crossfadeActiveNow: boolean;

  outputDeviceId: string;
  outputDeviceName: string;
  outputDeviceType: string;
  outputMode: string;
  outputSampleRate: number;
  outputChannels: number;
  outputSampleFormat: string;
  bufferFillPct: number;
  totalLatencyMs: number;

  telemetry: TelemetrySnapshot;
}

export const audioCenterApi = {
  // EQ
  getEqSettings: () => invoke<FullEqSettings>('get_eq_settings'),
  setEqSettings: (settings: FullEqSettings) => invoke<FullEqSettings>('set_eq_settings', { settings }),
  getEqFrequencyResponse: (settings?: FullEqSettings, points = 160) =>
    invoke<EqFrequencyResponse>('get_eq_frequency_response', { settings: settings ?? null, points }),
  setEqMode: (mode: EqMode, keepEnabled = true) =>
    invoke<FullEqSettings>('set_eq_mode', { mode, keepEnabled }),
  exportEqConfig: () => invoke<string>('export_eq_config'),
  importEqConfig: (json: string) => invoke<FullEqSettings>('import_eq_config', { json }),

  // Effects & Presets
  getEffectsSettings: () => invoke<EffectsChainSettings>('get_effects_settings'),
  setEffectsSettings: (settings: EffectsChainSettings) =>
    invoke<EffectsChainSettings>('set_effects_settings', { settings }),
  getEffectDescriptors: () => invoke<EffectDescriptor[]>('get_effect_descriptors'),
  getPresetCatalog: () => invoke<PresetCatalogResponse>('get_preset_catalog'),
  applyAudioPreset: (presetId: string) =>
    invoke<{ preset: AudioPreset; eq: FullEqSettings; effects: EffectsChainSettings }>('apply_audio_preset', {
      presetId,
    }),
  saveCustomPreset: (payload: {
    id?: string | null;
    name: string;
    description: string;
    eq?: FullEqSettings | null;
    effects?: EffectsChainSettings | null;
  }) => invoke<PresetCatalogResponse>('save_custom_preset', payload),
  deleteCustomPreset: (presetId: string) =>
    invoke<PresetCatalogResponse>('delete_custom_preset', { presetId }),
  duplicateAudioPreset: (presetId: string, newName: string) =>
    invoke<PresetCatalogResponse>('duplicate_audio_preset', { presetId, newName }),
  renameCustomPreset: (presetId: string, newName: string) =>
    invoke<PresetCatalogResponse>('rename_custom_preset', { presetId, newName }),
  bindPresetToDevice: (deviceId: string, presetId: string | null) =>
    invoke<PresetCatalogResponse>('bind_preset_to_device', { deviceId, presetId }),
  bindPresetToSong: (songId: number, presetId: string | null) =>
    invoke<PresetCatalogResponse>('bind_preset_to_song', { songId, presetId }),
  resetAudioPresets: () => invoke<PresetCatalogResponse>('reset_audio_presets'),
  exportAudioPresets: () => invoke<string>('export_audio_presets'),
  importAudioPresets: (json: string) => invoke<PresetCatalogResponse>('import_audio_presets', { json }),

  // ReplayGain & EBU R128
  getReplaygainSettings: () => invoke<ReplayGainSettings>('get_replaygain_settings'),
  setReplaygainSettings: (settings: ReplayGainSettings) =>
    invoke<ReplayGainSettings>('set_replaygain_settings', { settings }),
  analyzeSongLoudness: (songId: number) => invoke<CachedLoudnessRow>('analyze_song_loudness', { songId }),
  analyzeAlbumLoudness: (album: string, artist: string) =>
    invoke<AlbumLoudnessReport>('analyze_album_loudness', { album, artist }),
  scanLibraryLoudness: (forceRescan = false) =>
    invoke<{ started: boolean; total: number }>('scan_library_loudness', { forceRescan }),
  cancelLoudnessScan: () => invoke<void>('cancel_loudness_scan'),
  getSongLoudnessInfo: (songId: number) => invoke<SongLoudnessDetail>('get_song_loudness_info', { songId }),
  listAnalyzedLoudness: (limit = 100) => invoke<CachedLoudnessRow[]>('list_analyzed_loudness', { limit }),

  // Transitions (Fade / Crossfade / Gapless)
  getTransitionSettings: () => invoke<PlaybackTransitionSettings>('get_transition_settings'),
  setTransitionSettings: (settings: PlaybackTransitionSettings) =>
    invoke<PlaybackTransitionSettings>('set_transition_settings', { settings }),

  // Channel Balance & Mixing
  getChannelSettings: () => invoke<ChannelSettings>('get_channel_settings'),
  setChannelSettings: (settings: ChannelSettings) =>
    invoke<ChannelSettings>('set_channel_settings', { settings }),

  // Spectrum Analyzer Config
  getSpectrumConfig: () => invoke<SpectrumAnalyzerConfig>('get_spectrum_config'),
  setSpectrumConfig: (config: SpectrumAnalyzerConfig) =>
    invoke<SpectrumAnalyzerConfig>('set_spectrum_config', { config }),
  setSpectrumEnabled: (enabled: boolean) => invoke<void>('set_spectrum_enabled', { enabled }),
  isSpectrumEnabled: () => invoke<boolean>('is_spectrum_enabled'),

  // Output Device, Resampling & Signal Chain Status
  listRichOutputDevices: () => invoke<RichOutputDevice[]>('list_output_devices'),
  getOutputSettings: () => invoke<OutputSettings>('get_output_settings'),
  setOutputSettings: (settings: OutputSettings) =>
    invoke<{ device: RichOutputDevice; settings: OutputSettings }>('set_output_settings', { settings }),
  getPlatformOutputCapabilities: () => invoke<PlatformBackendCapability[]>('get_platform_output_capabilities'),
  getAudioPipelineStatus: () => invoke<AudioPipelineStatus>('get_audio_pipeline_status'),
  resetAudioClipCounter: () => invoke<void>('reset_audio_clip_counter'),

  // Master Config Persistence
  exportMasterAudioConfig: () => invoke<string>('export_master_audio_config'),
  importMasterAudioConfig: (json: string) => invoke<void>('import_master_audio_config', { json }),
  saveDeviceAudioProfile: (deviceId: string) => invoke<void>('save_device_audio_profile', { deviceId }),
};
