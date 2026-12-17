import { mount } from 'svelte';
import MiniPlayer from './components/MiniPlayer.svelte';
import './app.css';

const darkMedia = window.matchMedia('(prefers-color-scheme: dark)');

function applyAppearance() {
  const stored = localStorage.getItem('rustmusic-theme');
  const dark = stored === 'dark' || (stored !== 'light' && darkMedia.matches);
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  const style = localStorage.getItem('rustmusic-style') || 'obsidian';
  document.documentElement.dataset.style = style;
}

applyAppearance();
// 主窗口切换明暗模式或视觉皮肤时，迷你窗口实时同步生效
window.addEventListener('storage', (e) => {
  if (!e.key || e.key === 'rustmusic-theme' || e.key === 'rustmusic-style') {
    applyAppearance();
  }
});
darkMedia.addEventListener('change', applyAppearance);
document.documentElement.classList.add('mini-window');
document.body.classList.add('mini-window');

const target = document.getElementById('app');
if (!target) throw new Error('Root element #app not found');

mount(MiniPlayer, { target });
