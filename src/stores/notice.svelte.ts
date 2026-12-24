/**
 * 全局轻量提示。
 *
 * 主要用于"点了应该有反应但失败了"的场景：点播的歌曲已不在库里、队列条目过期、
 * 队列操作失败等。这类错误以前只进 console，用户看到的是"点了没反应"。
 *
 * 同一个位置也承接音频引擎推送的 player-error（版权受限自动跳过等），
 * 避免两个提示条叠在一起。
 */
export interface NoticeAction {
  label: string;
  run: () => void;
}

class NoticeStore {
  message = $state<string | null>(null);
  action = $state<NoticeAction | null>(null);
  private timer: ReturnType<typeof setTimeout> | null = null;

  show(message: string, ms = 5000, action: NoticeAction | null = null) {
    this.message = message;
    this.action = action;
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.message = null;
      this.action = null;
      this.timer = null;
    }, ms);
  }

  clear() {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    this.message = null;
    this.action = null;
  }
}

export const noticeStore = new NoticeStore();
