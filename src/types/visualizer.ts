/** 频谱可视化模式（与 AudioVisualizer 的 mode 属性一致） */
export type SpectrumMode = 'bars' | 'circular' | 'fluid' | 'bands';

/** 后端 visualizer::models::SpectrumFrame */
export interface SpectrumFrame {
  sequence: number;
  timestampMs: number;
  sampleRate: number;
  bandLevels: number[];
  lowEnergy: number;
  midEnergy: number;
  highEnergy: number;
  overallRms: number;
  beatPulse: number;
}
