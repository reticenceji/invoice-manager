/* 界面缩放（Ctrl + = / Ctrl + - / Ctrl + 0）。
 *
 * 用 WebView 自己的页面缩放（webkit_zoom_level）而不是 CSS transform：
 * 缩放后浏览器会按新的字号重新排版、重新栅格化文字，所以放大不会发虚。
 * 比例保存在 localStorage，下次启动沿用；设置页的「界面缩放」卡片复用同一状态。 */

import { toast } from './ui.js';

const STORAGE_KEY = 'ui.zoom';
const LEVELS = [0.6, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5];
const DEFAULT_LEVEL = 1;

let current = DEFAULT_LEVEL;

/** 取和 level 最接近的档位下标。 */
function nearestIndex(level) {
  let best = 0;
  for (let i = 1; i < LEVELS.length; i += 1) {
    if (Math.abs(LEVELS[i] - level) < Math.abs(LEVELS[best] - level)) best = i;
  }
  return best;
}

function percent(level) {
  return `${Math.round(level * 100)}%`;
}

/** 同步页面上所有显示缩放比例的占位（设置页卡片）。 */
function syncLabels() {
  document.querySelectorAll('[data-zoom-value]').forEach((el) => {
    el.textContent = percent(current);
  });
}

/**
 * 应用缩放比例。
 * @param {number} level 1 = 100%
 * @param {{announce?: boolean}} [options] announce=false 时静默应用（启动时用）
 */
async function applyZoom(level, { announce = true } = {}) {
  const clamped = Math.min(Math.max(level, LEVELS[0]), LEVELS[LEVELS.length - 1]);
  const invoke = globalThis.__TAURI__?.core?.invoke;
  if (!invoke) return;
  try {
    await invoke('set_zoom', { level: clamped });
  } catch (err) {
    console.error('设置缩放失败', err);
    return;
  }
  current = clamped;
  try {
    localStorage.setItem(STORAGE_KEY, String(clamped));
  } catch {
    /* 存储不可用时只影响下次启动的默认值 */
  }
  syncLabels();
  if (announce) toast(`界面缩放 ${percent(clamped)}`, 'info', 1400);
}

/** 当前缩放比例（1 = 100%）。 */
export function getZoom() {
  return current;
}

/** 放大一档。 */
export function zoomIn() {
  const next = Math.min(nearestIndex(current) + 1, LEVELS.length - 1);
  applyZoom(LEVELS[next]);
}

/** 缩小一档。 */
export function zoomOut() {
  const next = Math.max(nearestIndex(current) - 1, 0);
  applyZoom(LEVELS[next]);
}

/** 恢复 100%。 */
export function zoomReset() {
  applyZoom(DEFAULT_LEVEL);
}

/** 注册快捷键并在启动时恢复上次的比例。 */
export function initZoom() {
  const saved = Number(localStorage.getItem(STORAGE_KEY));
  if (Number.isFinite(saved) && saved > 0) {
    applyZoom(saved, { announce: false });
  }

  window.addEventListener('keydown', (event) => {
    // macOS 习惯用 Cmd；Windows / Linux 用 Ctrl。
    if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
    const key = event.key;
    if (key === '=' || key === '+' || key === 'Add') {
      event.preventDefault();
      zoomIn();
    } else if (key === '-' || key === '_' || key === 'Subtract') {
      event.preventDefault();
      zoomOut();
    } else if (key === '0') {
      event.preventDefault();
      zoomReset();
    }
  });
}
