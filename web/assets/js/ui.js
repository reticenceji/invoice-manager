/* 通用 UI 工具：转义、格式化、弹窗、提示、确认框。 */

export function esc(value) {
  return String(value ?? '').replace(/[&<>"']/g, (ch) => {
    switch (ch) {
      case '&':
        return '&amp;';
      case '<':
        return '&lt;';
      case '>':
        return '&gt;';
      case '"':
        return '&quot;';
      default:
        return '&#39;';
    }
  });
}

export function fmtMoney(cents, placeholder = '—') {
  if (cents === null || cents === undefined) return placeholder;
  return `¥${(cents / 100).toLocaleString('zh-CN', {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  })}`;
}

export function fmtBytes(bytes) {
  if (!bytes) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
}

export function todayLocal() {
  const now = new Date();
  const pad = (n) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

/** 2026-11-29 → 2026/11/29，仅用于日期输入框展示。 */
export function toDisplayDate(value) {
  if (!value) return '';
  return String(value).replace(/-/g, '/');
}

function makeIsoDate(year, month, day) {
  if (!Number.isInteger(year) || year < 1900 || year > 2200) return null;
  if (!Number.isInteger(month) || month < 1 || month > 12) return null;
  if (!Number.isInteger(day) || day < 1 || day > 31) return null;
  const date = new Date(Date.UTC(year, month - 1, day));
  if (date.getUTCFullYear() !== year || date.getUTCMonth() !== month - 1 || date.getUTCDate() !== day) {
    return null;
  }
  const pad = (n) => String(n).padStart(2, '0');
  return `${year}-${pad(month)}-${pad(day)}`;
}

/**
 * 解析用户输入的日期，返回 YYYY-MM-DD；无效返回 null。
 * 支持 2026/11/29、2026-11-29、2026年11月29日、20261129；
 * 只输入月/日时（如 11/29）自动使用当前年份。
 */
export function parseDateText(value) {
  const cleaned = String(value ?? '')
    .trim()
    .replace(/\s+/g, '')
    .replace(/[年月]/g, '/')
    .replace(/[日号]/g, '')
    .replace(/[.\-／]/g, '/');
  if (!cleaned) return null;

  let match = /^(\d{4})\/(\d{1,2})\/(\d{1,2})$/.exec(cleaned);
  if (match) return makeIsoDate(Number(match[1]), Number(match[2]), Number(match[3]));

  match = /^(\d{1,2})\/(\d{1,2})$/.exec(cleaned);
  if (match) return makeIsoDate(new Date().getFullYear(), Number(match[1]), Number(match[2]));

  match = /^(\d{4})(\d{2})(\d{2})$/.exec(cleaned);
  if (match) return makeIsoDate(Number(match[1]), Number(match[2]), Number(match[3]));

  return null;
}

/** 统一的日期输入：文本输入 + 日历按钮，占位符固定为 yyyy/mm/dd。 */
export function dateInputHtml({ name, value = '', required = false, placeholder = 'yyyy/mm/dd', id = '' }) {
  const iso = /^\d{4}-\d{2}-\d{2}$/.test(String(value)) ? String(value) : parseDateText(value) || '';
  const display = iso ? toDisplayDate(iso) : String(value ?? '');
  return `<span class="date-input">
    <input
      type="text"
      ${id ? `id="${esc(id)}"` : ''}
      name="${esc(name)}"
      value="${esc(display)}"
      placeholder="${esc(placeholder)}"
      autocomplete="off"
      inputmode="numeric"
      ${required ? 'required' : ''}
      data-date-input
    />
    <button type="button" class="date-pick" data-date-pick title="打开日历" aria-label="打开日历">📅</button>
    <input type="date" class="date-native" data-date-native tabindex="-1" aria-hidden="true" value="${esc(iso)}" />
  </span>`;
}

export function bindDateInputs(root = document) {
  root.querySelectorAll('[data-date-input]').forEach((input) => {
    if (input.dataset.dateBound === '1') return;
    input.dataset.dateBound = '1';
    const wrapper = input.closest('.date-input');
    const picker = wrapper?.querySelector('[data-date-pick]');
    const native = wrapper?.querySelector('[data-date-native]');

    const normalize = () => {
      if (!input.value.trim()) return;
      const iso = parseDateText(input.value);
      if (iso) input.value = toDisplayDate(iso);
    };
    input.addEventListener('blur', normalize);
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') normalize();
    });

    picker?.addEventListener('click', () => {
      if (!native) return;
      native.value = parseDateText(input.value) || todayLocal();
      try {
        native.showPicker();
      } catch {
        try {
          native.focus();
          native.click();
        } catch {
          /* 浏览器不支持时忽略，用户仍可手动输入 */
        }
      }
    });

    native?.addEventListener('change', () => {
      if (!native.value) return;
      input.value = toDisplayDate(native.value);
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
  });
}

export function isOverdue(deadline) {
  return Boolean(deadline) && deadline < todayLocal();
}

export const REIMBURSE_LABELS = {
  pending: '待报销',
  submitted: '已提交',
  reimbursed: '已报销',
};

export const PROJECT_STATUS_LABELS = {
  active: '进行中',
  done: '已完成',
  archived: '已归档',
};

export function reimburseBadge(status) {
  const cls = status === 'reimbursed' ? 'green' : status === 'submitted' ? 'blue' : 'amber';
  return `<span class="badge ${cls}">${esc(REIMBURSE_LABELS[status] ?? status)}</span>`;
}

export function projectStatusBadge(status) {
  const cls = status === 'active' ? 'blue' : status === 'done' ? 'green' : 'gray';
  return `<span class="badge ${cls}">${esc(PROJECT_STATUS_LABELS[status] ?? status)}</span>`;
}

export function progressBar(done, total) {
  if (!total) return '<span class="progress-text">无要求</span>';
  const percent = Math.max(0, Math.min(100, Math.round((done / total) * 100)));
  const full = done >= total ? 'is-full' : '';
  return `<span class="progress-wrap"><span class="progress ${full}"><span style="width:${percent}%"></span></span><span class="progress-text">${done}/${total}</span></span>`;
}

export function formToObject(form) {
  const data = {};
  if (!form) return data;
  for (const element of form.elements) {
    if (!element.name) continue;
    if (element.type === 'checkbox') {
      data[element.name] = element.checked;
    } else if (element.type === 'radio') {
      if (element.checked) data[element.name] = element.value;
    } else {
      data[element.name] = element.value.trim();
    }
  }
  return data;
}

export function toast(message, type = 'info', duration = 3600) {
  const root = document.getElementById('toast-root');
  if (!root) return;
  const el = document.createElement('div');
  el.className = `toast ${type}`;
  el.textContent = message;
  el.addEventListener('click', () => el.remove());
  root.appendChild(el);
  while (root.children.length > 4) root.firstElementChild.remove();
  setTimeout(() => el.remove(), duration);
}

let modalKeyHandler = null;
let modalClosed = false;

/**
 * 打开模态框。onOk 接收 (form, modalRoot)；返回 false 表示校验失败、保持打开。
 * onClose 在任意关闭方式（确认/取消/遮罩/Esc）后触发一次。
 */
export function openModal({
  title,
  body,
  okText = '保存',
  cancelText = '取消',
  wide = false,
  hideFooter = false,
  onOk = null,
  onClose = null,
  onMount = null,
}) {
  closeModal();
  modalClosed = false;
  const root = document.getElementById('modal-root');
  root.innerHTML = `
    <div class="modal-backdrop">
      <div class="modal ${wide ? 'wide' : ''}" role="dialog" aria-modal="true" aria-label="${esc(title)}">
        <div class="modal-head">
          <h2>${esc(title)}</h2>
          <button type="button" class="btn icon ghost" data-close aria-label="关闭">✕</button>
        </div>
        <div class="modal-body">${body}</div>
        ${
          hideFooter
            ? ''
            : `<div class="modal-foot">
                 <button type="button" class="btn ghost" data-close>${esc(cancelText)}</button>
                 <button type="button" class="btn primary" data-ok>${esc(okText)}</button>
               </div>`
        }
      </div>
    </div>`;

  const backdrop = root.querySelector('.modal-backdrop');
  const okButton = root.querySelector('[data-ok]');
  const form = root.querySelector('form');

  const close = () => {
    if (modalClosed) return;
    modalClosed = true;
    closeModal();
    onClose?.();
  };

  root.querySelectorAll('[data-close]').forEach((button) => button.addEventListener('click', close));
  backdrop.addEventListener('mousedown', (event) => {
    if (event.target === backdrop) close();
  });

  const confirm = async (event) => {
    event?.preventDefault();
    if (!onOk) {
      close();
      return;
    }
    if (okButton) okButton.disabled = true;
    try {
      const result = await onOk(form, root);
      if (result !== false) close();
    } catch (err) {
      toast(err?.message || '操作失败', 'error', 5000);
    } finally {
      if (okButton) okButton.disabled = false;
    }
  };

  if (form) form.addEventListener('submit', confirm);
  okButton?.addEventListener('click', confirm);

  modalKeyHandler = (event) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      close();
    }
  };
  document.addEventListener('keydown', modalKeyHandler);

  onMount?.(root);
  const firstField = root.querySelector('.modal-body input:not([type="hidden"]), .modal-body select, .modal-body textarea');
  if (firstField) setTimeout(() => firstField.focus(), 40);
}

export function closeModal() {
  const root = document.getElementById('modal-root');
  if (root) root.innerHTML = '';
  if (modalKeyHandler) {
    document.removeEventListener('keydown', modalKeyHandler);
    modalKeyHandler = null;
  }
}

export function confirmDialog({ title = '确认操作', message, okText = '确认', danger = true }) {
  return new Promise((resolve) => {
    let settled = false;
    const settle = (value) => {
      if (settled) return;
      settled = true;
      closeModal();
      resolve(value);
    };
    openModal({
      title,
      body: `<p class="confirm-message">${esc(message)}</p>`,
      okText,
      onOk: async () => {
        settle(true);
        return false;
      },
      onClose: () => settle(false),
    });
    const okButton = document.querySelector('#modal-root [data-ok]');
    if (okButton) {
      okButton.classList.remove('primary');
      okButton.classList.add(danger ? 'danger' : 'primary');
    }
  });
}

export function errorCard(message) {
  return `<div class="error-card"><strong>加载失败：</strong>${esc(message)}<div class="actions" style="margin-top:14px"><a class="btn" href="#/dashboard">回到概览</a></div></div>`;
}

export function emptyState({ title, hint = '', action = '' }) {
  return `<div class="empty"><h3>${esc(title)}</h3>${hint ? `<p>${esc(hint)}</p>` : ''}${action}</div>`;
}
