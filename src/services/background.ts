import { invoke } from '@tauri-apps/api/core';

export type BackgroundMode = 'none' | 'preset' | 'color' | 'image';
export type BackgroundFit = 'cover' | 'contain';

export interface CustomBackgroundConfig {
  mode: BackgroundMode;
  presetId: string;
  color: string;
  colorSecondary: string;
  gradientAngle: number;
  imagePath: string | null;
  blurredPath: string | null;
  fit: BackgroundFit;
  blur: number;
  overlay: number;
  surfaceOpacity: number;
  applyToLyrics: boolean;
}

export const DEFAULT_CUSTOM_BACKGROUND: CustomBackgroundConfig = {
  mode: 'none',
  presetId: 'nebula',
  color: '#1b233a',
  colorSecondary: '#2d1f3d',
  gradientAngle: 135,
  imagePath: null,
  blurredPath: null,
  fit: 'cover',
  blur: 0,
  overlay: 36,
  surfaceOpacity: 68,
  applyToLyrics: false,
};

export interface BackgroundPreset {
  id: string;
  name: string;
  desc: string;
  /** 复合多层次工作室渐变（零图片解码开销） */
  css: string;
  /** 缩略卡片预览色 */
  preview: string;
}

/**
 * 8 套精选工作室级氛围渐变背景（兼顾深色与浅色界面的可读性与视觉层次）。
 */
export const BACKGROUND_PRESETS: BackgroundPreset[] = [
  {
    id: 'nebula',
    name: '星云曜夜',
    desc: '深空靛蓝与电光紫光晕',
    css: 'radial-gradient(70% 60% at 18% 15%, rgba(124, 117, 255, 0.52) 0%, transparent 65%), radial-gradient(65% 58% at 85% 82%, rgba(56, 189, 248, 0.36) 0%, transparent 66%), linear-gradient(145deg, #0b1024 0%, #151734 52%, #0c1626 100%)',
    preview: 'linear-gradient(135deg, #4f46e5 0%, #1e1b4b 54%, #0284c7 100%)',
  },
  {
    id: 'aurora',
    name: '北境极光',
    desc: '翡翠青绿与冷冽深海蓝',
    css: 'radial-gradient(66% 58% at 22% 20%, rgba(16, 185, 129, 0.44) 0%, transparent 64%), radial-gradient(68% 60% at 80% 78%, rgba(34, 211, 238, 0.38) 0%, transparent 64%), linear-gradient(150deg, #071921 0%, #0b242c 48%, #0c1729 100%)',
    preview: 'linear-gradient(135deg, #10b981 0%, #0e7490 55%, #0f172a 100%)',
  },
  {
    id: 'sunset',
    name: '落日琥珀',
    desc: '暖橙霞光与暮色紫红',
    css: 'radial-gradient(68% 58% at 20% 22%, rgba(251, 146, 60, 0.48) 0%, transparent 64%), radial-gradient(65% 56% at 82% 80%, rgba(244, 63, 94, 0.38) 0%, transparent 66%), linear-gradient(145deg, #211019 0%, #2d161b 52%, #170e1c 100%)',
    preview: 'linear-gradient(135deg, #f97316 0%, #e11d48 56%, #2e1065 100%)',
  },
  {
    id: 'sakura',
    name: '樱雾流光',
    desc: '柔粉丝绒与丁香暮紫',
    css: 'radial-gradient(66% 56% at 24% 20%, rgba(244, 114, 182, 0.46) 0%, transparent 66%), radial-gradient(62% 58% at 78% 76%, rgba(167, 139, 250, 0.42) 0%, transparent 66%), linear-gradient(140deg, #27152a 0%, #311d38 52%, #1b1730 100%)',
    preview: 'linear-gradient(135deg, #f472b6 0%, #a855f7 56%, #312e81 100%)',
  },
  {
    id: 'ocean',
    name: '深海潮汐',
    desc: '克莱因蓝与微光碧波',
    css: 'radial-gradient(72% 60% at 15% 85%, rgba(14, 165, 233, 0.46) 0%, transparent 66%), radial-gradient(62% 54% at 86% 18%, rgba(99, 102, 241, 0.4) 0%, transparent 66%), linear-gradient(155deg, #071529 0%, #0d2342 52%, #081326 100%)',
    preview: 'linear-gradient(135deg, #0ea5e9 0%, #2563eb 54%, #0f172a 100%)',
  },
  {
    id: 'forest',
    name: '林间松雾',
    desc: '静谧松林与晨曦柔绿',
    css: 'radial-gradient(68% 58% at 25% 18%, rgba(52, 211, 153, 0.36) 0%, transparent 64%), radial-gradient(64% 56% at 80% 82%, rgba(20, 184, 166, 0.32) 0%, transparent 66%), linear-gradient(148deg, #0a1813 0%, #10261d 52%, #091412 100%)',
    preview: 'linear-gradient(135deg, #34d399 0%, #0f766e 56%, #052e16 100%)',
  },
  {
    id: 'vinyl-gold',
    name: '黑胶鎏金',
    desc: '复古唱片厅暖金氛围',
    css: 'radial-gradient(68% 58% at 22% 20%, rgba(245, 158, 11, 0.42) 0%, transparent 64%), radial-gradient(62% 54% at 82% 84%, rgba(180, 83, 9, 0.36) 0%, transparent 66%), linear-gradient(148deg, #1b130b 0%, #261a10 52%, #130e0b 100%)',
    preview: 'linear-gradient(135deg, #f59e0b 0%, #b45309 55%, #1c1917 100%)',
  },
  {
    id: 'silk-mist',
    name: '晨雾丝绒',
    desc: '浅色清透冰蓝与云雾紫',
    css: 'radial-gradient(70% 60% at 18% 18%, rgba(129, 140, 248, 0.34) 0%, transparent 65%), radial-gradient(68% 60% at 84% 82%, rgba(56, 189, 248, 0.3) 0%, transparent 65%), linear-gradient(140deg, #dde6f7 0%, #ebe7f7 52%, #dbeaf5 100%)',
    preview: 'linear-gradient(135deg, #c7d2fe 0%, #e0e7ff 52%, #bae6fd 100%)',
  },
];

export function findBackgroundPreset(id: string): BackgroundPreset {
  return BACKGROUND_PRESETS.find((p) => p.id === id) ?? BACKGROUND_PRESETS[0];
}

export function buildColorBackgroundCss(cfg: CustomBackgroundConfig): string {
  const c1 = cfg.color || '#1b233a';
  const c2 = (cfg.colorSecondary || '').trim();
  if (!c2) return c1;
  const angle = Number.isFinite(cfg.gradientAngle) ? ((cfg.gradientAngle % 360) + 360) % 360 : 135;
  return `linear-gradient(${angle}deg, ${c1} 0%, ${c2} 100%)`;
}

/**
 * 利用 WebView2 原生解码能力将用户选择的任意常见图片（JPG / PNG / WebP / BMP / AVIF / GIF）
 * 在离屏 Canvas 上等比缩放至 ≤1920×1080 并编码为高质量 JPEG Base64，
 * 既支持全部现代图片格式，又大幅减小 IPC 传输与磁盘占用。
 */
export async function normalizeImageFileToBase64(file: File): Promise<string> {
  if (!file.type.startsWith('image/') && !/\.(jpe?g|png|webp|bmp|avif|gif)$/i.test(file.name)) {
    throw new Error('请选择图片文件（支持 JPG、PNG、WebP、BMP、AVIF）');
  }
  if (file.size > 30 * 1024 * 1024) {
    throw new Error('所选图片超过 30 MB，请换一张稍小的图片');
  }

  const MAX_W = 1920;
  const MAX_H = 1080;

  let width = 0;
  let height = 0;
  let drawable: CanvasImageSource;
  let cleanup = () => {};

  if (typeof createImageBitmap === 'function') {
    const bmp = await createImageBitmap(file);
    width = bmp.width;
    height = bmp.height;
    drawable = bmp;
    cleanup = () => bmp.close();
  } else {
    const objUrl = URL.createObjectURL(file);
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error('无法读取该图片，请确认文件未损坏'));
      el.src = objUrl;
    });
    width = img.naturalWidth;
    height = img.naturalHeight;
    drawable = img;
    cleanup = () => URL.revokeObjectURL(objUrl);
  }

  try {
    if (!width || !height) {
      throw new Error('图片尺寸无效');
    }
    const scale = Math.min(1, MAX_W / width, MAX_H / height);
    const outW = Math.max(1, Math.round(width * scale));
    const outH = Math.max(1, Math.round(height * scale));

    const canvas = document.createElement('canvas');
    canvas.width = outW;
    canvas.height = outH;
    const ctx = canvas.getContext('2d');
    if (!ctx) {
      throw new Error('浏览器画布初始化失败');
    }
    // 透明 PNG 铺一层深色底，避免转 JPEG 后出现异常杂色
    ctx.fillStyle = '#0d0f16';
    ctx.fillRect(0, 0, outW, outH);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(drawable, 0, 0, outW, outH);

    const dataUrl = canvas.toDataURL('image/jpeg', 0.9);
    const comma = dataUrl.indexOf(',');
    if (comma < 0) {
      throw new Error('编码背景图片失败');
    }
    return dataUrl.slice(comma + 1);
  } finally {
    cleanup();
  }
}

export const backgroundApi = {
  async get(): Promise<CustomBackgroundConfig> {
    return invoke<CustomBackgroundConfig>('get_custom_background');
  },

  async save(config: CustomBackgroundConfig): Promise<CustomBackgroundConfig> {
    return invoke<CustomBackgroundConfig>('set_custom_background', { config });
  },

  async importImage(dataBase64: string, blur?: number): Promise<CustomBackgroundConfig> {
    return invoke<CustomBackgroundConfig>('import_custom_background_image', {
      dataBase64,
      blur,
    });
  },

  async clearImage(): Promise<CustomBackgroundConfig> {
    return invoke<CustomBackgroundConfig>('clear_custom_background_image');
  },
};
