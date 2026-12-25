import { mount } from 'svelte';
import DesktopLyrics from './components/DesktopLyrics.svelte';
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
window.addEventListener('storage', (e) => {
  if (!e.key || e.key === 'rustmusic-theme' || e.key === 'rustmusic-style') {
    applyAppearance();
  }
});
darkMedia.addEventListener('change', applyAppearance);

const target = document.getElementById('app');
if (!target) throw new Error('Root element #app not found');

mount(DesktopLyrics, { target });
