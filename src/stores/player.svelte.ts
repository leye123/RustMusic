import type { PlayerState } from '../types/music';

const initialState: PlayerState = {
  playing: false,
  positionMs: 0,
  durationMs: 0,
  volume: 80,
  muted: false,
  mode: 'listLoop',
  currentSongId: null,
  currentSongTitle: '',
  currentSongArtist: '',
  queueLen: 0,
  sampleRate: 0,
  bitsPerSample: 0,
};

/// 全局播放状态（Svelte 5 runes），由 App 初始化并订阅后端事件
class PlayerStore {
  state = $state<PlayerState>({ ...initialState });
  connected = $state(false);

  update(next: PlayerState) {
    this.state = next;
    this.connected = true;
  }
}

export const playerStore = new PlayerStore();
