/* 浅色 / 深色 / 跟随系统。
 *
 * - 主题写在 <html data-theme="light|dark"> 上，CSS 只覆盖颜色变量；
 * - 首屏由 theme-init.js 先设一次，避免深色模式闪白；
 * - 选择存在 localStorage；「跟随系统」时监听 prefers-color-scheme；
 * - 顶栏按钮在亮/暗之间切换，设置页「外观」可显式选三种模式。 */

const STORAGE_KEY = 'ui.theme';
const MEDIA = '(prefers-color-scheme: dark)';
const MODES = ['system', 'light', 'dark'];

let preference = readPreference();

function readPreference() {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    return MODES.includes(saved) ? saved : 'system';
  } catch {
    return 'system';
  }
}

function systemPrefersDark() {
  return window.matchMedia(MEDIA).matches;
}

function effectiveTheme(mode = preference) {
  if (mode === 'light' || mode === 'dark') return mode;
  return systemPrefersDark() ? 'dark' : 'light';
}

/** 当前偏好（system / light / dark），不是实际生效的主题。 */
export function getThemePreference() {
  return preference;
}

/** 同步顶栏按钮图标和设置页的选中态；切换路由后由 main.js 再调一次。 */
export function syncThemeUI() {
  const theme = effectiveTheme();
  const toggle = document.querySelector('[data-theme-toggle]');
  if (toggle) {
    const toDark = theme !== 'dark';
    toggle.title = toDark ? '切换到深色模式' : '切换到浅色模式';
    toggle.setAttribute('aria-label', toggle.title);
  }
  document.querySelectorAll('[data-theme-option]').forEach((option) => {
    option.classList.toggle('active', option.dataset.themeOption === preference);
  });
}

function applyTheme() {
  document.documentElement.dataset.theme = effectiveTheme();
  syncThemeUI();
}

/** 设置主题偏好：'system' | 'light' | 'dark'。 */
export function setTheme(mode) {
  preference = MODES.includes(mode) ? mode : 'system';
  try {
    localStorage.setItem(STORAGE_KEY, preference);
  } catch {
    /* 存不下就只在本次运行生效 */
  }
  applyTheme();
}

/** 注册交互，并在启动时应用一次（theme-init.js 已经先设过 <html>）。 */
export function initTheme() {
  applyTheme();

  window.matchMedia(MEDIA).addEventListener('change', () => {
    if (preference === 'system') applyTheme();
  });

  document.addEventListener('click', (event) => {
    if (!(event.target instanceof Element)) return;
    const toggle = event.target.closest('[data-theme-toggle]');
    if (toggle) {
      // 顶栏按钮是「切到当前的反面」，因此会从「跟随系统」变成显式选择。
      setTheme(effectiveTheme() === 'dark' ? 'light' : 'dark');
      return;
    }
    const option = event.target.closest('[data-theme-option]');
    if (option) setTheme(option.dataset.themeOption);
  });
}
