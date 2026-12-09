import { mount } from 'svelte';
import MiniPlayer from './components/MiniPlayer.svelte';
import './app.css';

// 迷你窗口跟随主界面主题（localStorage 里存的是 'system' | 'light' | 'dark'）
const stored = localStorage.getItem('rustmusic-theme');
const prefersDark = window.matchMedia('(prefers-color-scheme: dark)').matches;
const dark = stored === 'dark' || (stored !== 'light' && prefersDark);
document.documentElement.dataset.theme = dark ? 'dark' : 'light';
document.body.classList.add('mini-window');

const target = document.getElementById('app');
if (!target) throw new Error('Root element #app not found');

mount(MiniPlayer, { target });
