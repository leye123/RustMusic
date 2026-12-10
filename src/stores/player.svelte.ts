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
    /*
     * 后端每 250ms 推一次完整状态。以前这里无条件整体替换对象，
     * 即使字段完全没变也会让所有读 state 的组件重新计算一遍。
     * 先做一次浅比较：真的变了才替换（播放中 positionMs 一直在变，
     * 所以这条路径不影响进度条；暂停/空闲时则完全不再触发更新）。
     */
    const cur = this.state;
    let changed = false;
    for (const key of Object.keys(next) as (keyof PlayerState)[]) {
      if (cur[key] !== next[key]) {
        changed = true;
        break;
      }
    }
    if (changed) this.state = next;
    this.connected = true;
  }
}

export const playerStore = new PlayerStore();
