/** 频谱与波形可视化模式（完整覆盖 6 大模式，同时兼容旧版 fluid / bands 别名） */
export type SpectrumMode =
  | 'bars'
  | 'line'
  | 'filled'
  | 'circular'
  | 'waveform'
  | 'stereo'
  | 'fluid'
  | 'bands';

/** 后端 visualizer::models::SpectrumFrame */
export interface SpectrumFrame {
  sequence: number;
  timestampMs: number;
  sampleRate: number;
  fftSize?: number;
  bandLevels: number[];
  leftBands?: number[];
  rightBands?: number[];
  waveform?: number[];
  waveformNeg?: number[];
  lowEnergy: number;
  midEnergy: number;
  highEnergy: number;
  overallRms: number;
  beatPulse: number;
}
