import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig({
  plugins: [svelte(), tailwindcss()],
  // 多入口：主窗口 index.html + 托盘悬浮迷你播放器 mini.html + 桌面悬浮歌词 desktop-lyrics.html
  build: {
    rollupOptions: {
      input: {
        main: 'index.html',
        mini: 'mini.html',
        desktopLyrics: 'desktop-lyrics.html',
      },
    },
  },
  // Tauri 需要固定端口且不清屏，便于 dev 与 CLI 协同
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    // tauri dev 会在 src-tauri/target 下写编译产物、临时文件与 WebView2 数据
    // （.cargo/config.toml 还把 TMP/TEMP 指到了 target/tmp）。不排除的话
    // 每次编译都会触发整页重载，直接打断正在进行的操作。
    watch: {
      ignored: ['**/src-tauri/target/**', '**/src-tauri/gen/**'],
    },
  },
});
