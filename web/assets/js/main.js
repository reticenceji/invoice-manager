import { loadBoot, refreshMissingBadge } from './state.js';
import { errorCard } from './ui.js';
import { initZoom } from './zoom.js';
import { initTheme, syncThemeUI } from './theme.js';
import dashboardView from './views/dashboard.js';
import projectsView from './views/projects.js';
import projectView from './views/project.js';
import searchView from './views/search.js';
import settingsView from './views/settings.js';

const routes = [
  { pattern: /^#\/dashboard\/?$/, tab: 'dashboard', view: dashboardView },
  { pattern: /^#\/projects(?:\?(.*))?$/, tab: 'projects', view: projectsView },
  { pattern: /^#\/projects\/([^/?]+)(?:\?(.*))?$/, tab: 'projects', view: projectView },
  { pattern: /^#\/search(?:\?(.*))?$/, tab: 'search', view: searchView },
  { pattern: /^#\/settings\/?$/, tab: 'settings', view: settingsView },
];

function safeDecode(value) {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

let renderToken = 0;

async function renderRoute() {
  const token = ++renderToken;
  const hash = location.hash || '#/dashboard';
  const route = routes.find((entry) => entry.pattern.test(hash));
  if (!route) {
    location.replace('#/dashboard');
    return;
  }

  document.querySelectorAll('#tabs a').forEach((link) => {
    link.classList.toggle('active', link.dataset.tab === route.tab);
  });

  const match = route.pattern.exec(hash);
  const params = match.slice(1).map((value) => (value === undefined ? undefined : safeDecode(value)));
  const queryString = hash.includes('?') ? hash.slice(hash.indexOf('?') + 1) : '';
  const container = document.getElementById('app');

  try {
    await route.view(container, {
      params,
      query: new URLSearchParams(queryString),
      hash,
    });
    syncThemeUI();
  } catch (err) {
    if (token !== renderToken) return;
    console.error(err);
    container.innerHTML = errorCard(err?.message || String(err));
  }
}

const globalSearch = document.getElementById('globalSearch');
globalSearch.addEventListener('keydown', (event) => {
  if (event.key !== 'Enter') return;
  event.preventDefault();
  const keyword = globalSearch.value.trim();
  const target = `#/search${keyword ? `?q=${encodeURIComponent(keyword)}` : ''}`;
  if (location.hash === target) {
    window.dispatchEvent(new Event('app:rerender'));
  } else {
    location.hash = target;
  }
});

window.addEventListener('hashchange', renderRoute);
window.addEventListener('app:rerender', renderRoute);
window.addEventListener('unhandledrejection', (event) => {
  console.error('未处理的异常', event.reason);
});

async function init() {
  initTheme();
  initZoom();
  try {
    await loadBoot();
  } catch (err) {
    document.getElementById('app').innerHTML = errorCard(
      `加载基础数据失败：${err.message}。请重新打开应用再试；如反复出现，请检查数据文件是否被其他程序占用或已损坏。`,
    );
    return;
  }
  refreshMissingBadge();
  if (!location.hash) location.replace('#/dashboard');
  renderRoute();
}

init();
