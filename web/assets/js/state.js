import { api } from './api.js';

export const state = {
  boot: null,
  missingCount: 0,
};

export async function loadBoot() {
  state.boot = await api.get('/api/bootstrap');
  return state.boot;
}

export async function refreshBoot() {
  await loadBoot();
  updateNavBadge();
  return state.boot;
}

export async function refreshMissingBadge() {
  try {
    const data = await api.get('/api/dashboard');
    state.missingCount = data.summary.missingItems;
    updateNavBadge();
  } catch {
    /* 徽标失败不影响主流程 */
  }
}

export function updateNavBadge() {
  const tab = document.querySelector('[data-tab="dashboard"]');
  if (!tab) return;
  let badge = tab.querySelector('.nav-badge');
  if (!badge) {
    badge = document.createElement('span');
    badge.className = 'nav-badge';
    tab.appendChild(badge);
  }
  badge.hidden = !(state.missingCount > 0);
  badge.textContent = state.missingCount > 99 ? '99+' : String(state.missingCount);
}
