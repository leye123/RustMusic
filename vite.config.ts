import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig({
  plugins: [svelte(), tailwindcss()],
  // 双入口：主窗口 index.html + 托盘悬浮迷你播放器 mini.html
  build: {
    rollupOptions: {
      input: {
        main: 'index.html',
        mini: 'mini.html',
      },
    },
  },
  // Tauri 需要固定端口且不清屏，便于 dev 与 CLI 协同
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
  },
});
