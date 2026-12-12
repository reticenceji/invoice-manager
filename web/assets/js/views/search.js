import { api, exportCsv } from '../api.js';
import { state } from '../state.js';
import {
  bindDateInputs,
  dateInputHtml,
  emptyState,
  esc,
  fmtMoney,
  parseDateText,
  progressBar,
  reimburseBadge,
  toast,
} from '../ui.js';

const EVIDENCE_OPTIONS = [
  ['all', '全部'],
  ['missing', '待补凭据'],
  ['complete', '凭据齐备'],
];

const STATUS_OPTIONS = [
  ['all', '全部'],
  ['pending', '待报销'],
  ['submitted', '已提交'],
  ['reimbursed', '已报销'],
];

const SORT_OPTIONS = [
  ['date_desc', '日期（新→旧）'],
  ['date_asc', '日期（旧→新）'],
  ['amount_desc', '金额（高→低）'],
  ['amount_asc', '金额（低→高）'],
  ['newest', '最近创建'],
];

const FILTER_KEYS = ['q', 'project_id', 'category_id', 'from', 'to', 'evidence', 'reimburse_status', 'sort'];

function optionHtml(options, selected) {
  return options
    .map(
      ([value, label]) =>
        `<option value="${esc(value)}" ${value === selected ? 'selected' : ''}>${esc(label)}</option>`,
    )
    .join('');
}

export default async function render(container, { query } = {}) {
  const boot = state.boot;
  const projects = (await api.get('/api/projects')).projects;
  const initial = new URLSearchParams(query?.toString() ?? '');
  const valueOf = (key, fallback = '') => initial.get(key) ?? fallback;

  const projectOptions = projects
    .map(
      (project) =>
        `<option value="${esc(project.id)}" ${
          project.id === valueOf('project_id') ? 'selected' : ''
        }>${esc(project.name)}</option>`,
    )
    .join('');
  const categoryOptions = boot.categories
    .map(
      (category) =>
        `<option value="${esc(category.id)}" ${
          category.id === valueOf('category_id') ? 'selected' : ''
        }>${esc(category.name)}</option>`,
    )
    .join('');

  container.innerHTML = `
    <div class="page-head">
      <div>
        <h1>搜索</h1>
        <p class="sub">支持项目名、条目、商户、备注、发票号；多个关键词用空格分隔</p>
      </div>
    </div>

    <div class="card">
      <form id="searchForm" class="filter-grid">
        <label class="field" style="grid-column: span 2">
          <span>关键词</span>
          <input name="q" value="${esc(valueOf('q'))}" placeholder="例如：打车 浙大 100%" autocomplete="off" />
        </label>
        <label class="field">
          <span>项目</span>
          <select name="project_id">
            <option value="">全部项目</option>
            ${projectOptions}
          </select>
        </label>
        <label class="field">
          <span>类别</span>
          <select name="category_id">
            <option value="">全部类别</option>
            ${categoryOptions}
          </select>
        </label>
        <label class="field">
          <span>开始日期</span>
          ${dateInputHtml({ name: 'from', value: valueOf('from') })}
        </label>
        <label class="field">
          <span>结束日期</span>
          ${dateInputHtml({ name: 'to', value: valueOf('to') })}
        </label>
        <label class="field">
          <span>凭据状态</span>
          <select name="evidence">${optionHtml(EVIDENCE_OPTIONS, valueOf('evidence', 'all'))}</select>
        </label>
        <label class="field">
          <span>报销状态</span>
          <select name="reimburse_status">${optionHtml(STATUS_OPTIONS, valueOf('reimburse_status', 'all'))}</select>
        </label>
        <label class="field">
          <span>排序</span>
          <select name="sort">${optionHtml(SORT_OPTIONS, valueOf('sort', 'date_desc'))}</select>
        </label>
        <div class="actions filter-actions">
          <button class="btn primary" type="submit">搜索</button>
          <button class="btn ghost" type="button" data-reset>重置</button>
          <button class="btn" type="button" data-export>导出 CSV</button>
        </div>
      </form>
    </div>

    <div class="card">
      <div class="card-head">
        <h2>结果</h2>
        <span id="searchSummary" class="muted small">加载中…</span>
      </div>
      <div id="searchResults"><div class="loading">加载中…</div></div>
    </div>
  `;

  const form = container.querySelector('#searchForm');
  const results = container.querySelector('#searchResults');
  const summary = container.querySelector('#searchSummary');
  bindDateInputs(container);

  function buildParams() {
    const params = new URLSearchParams();
    for (const key of FILTER_KEYS) {
      let value = form.elements[key]?.value?.trim();
      if (!value) continue;
      if (key === 'from' || key === 'to') {
        value = parseDateText(value) || '';
        if (!value) continue;
      }
      if (key === 'evidence' && value === 'all') continue;
      if (key === 'reimburse_status' && value === 'all') continue;
      if (key === 'sort' && value === 'date_desc') continue;
      params.set(key, value);
    }
    return params;
  }

  function validateDates() {
    const fromRaw = form.elements.from.value.trim();
    const toRaw = form.elements.to.value.trim();
    const from = fromRaw ? parseDateText(fromRaw) : null;
    const to = toRaw ? parseDateText(toRaw) : null;
    if (fromRaw && !from) {
      toast('开始日期格式应为 yyyy/mm/dd', 'error');
      return false;
    }
    if (toRaw && !to) {
      toast('结束日期格式应为 yyyy/mm/dd', 'error');
      return false;
    }
    if (from && to && from > to) {
      toast('开始日期不能晚于结束日期', 'error');
      return false;
    }
    return true;
  }

  function rowHtml(row) {
    return `
      <tr class="item-row" data-href="#/projects/${esc(row.projectId)}?item=${esc(row.id)}" tabindex="0">
        <td class="small muted">${esc(row.expenseDate)}</td>
        <td class="small">${esc(row.projectName)}</td>
        <td>
          <div class="item-title">${esc(row.title)}</div>
          <div class="muted small">${esc(row.payee || '—')}</div>
        </td>
        <td class="small">${esc(row.categoryName || '未分类')}</td>
        <td class="num">${fmtMoney(row.amountCents)}</td>
        <td>${progressBar(row.reqDone, row.reqRequired)}</td>
        <td>${reimburseBadge(row.reimburseStatus)}</td>
        <td>
          ${
            row.missingNames && row.missingNames.length > 0
              ? `<span class="missing-chips">${row.missingNames
                  .map((name) => `<span class="badge red">${esc(name)}</span>`)
                  .join('')}</span>`
              : '<span class="badge green">齐备</span>'
          }
        </td>
      </tr>`;
  }

  async function loadResults() {
    const filters = buildParams();
    const apiParams = new URLSearchParams(filters);
    apiParams.set('limit', '200');
    history.replaceState(null, '', `#/search${filters.toString() ? `?${filters.toString()}` : ''}`);

    results.innerHTML = '<div class="loading">搜索中…</div>';
    try {
      const data = await api.get(`/api/search?${apiParams.toString()}`);
      summary.textContent = `共 ${data.total} 条 · 合计 ${fmtMoney(data.totalAmountCents)}${
        data.total > data.rows.length ? `（当前显示前 ${data.rows.length} 条，请缩小范围）` : ''
      }`;
      if (data.rows.length === 0) {
        results.innerHTML = emptyState({
          title: '没有匹配的条目',
          hint: '换个关键词，或放宽类别、日期与凭据状态筛选。',
        });
        return;
      }
      results.innerHTML = `
        <div class="table-wrap">
          <table>
            <thead>
              <tr>
                <th>日期</th>
                <th>项目</th>
                <th>条目 / 商户</th>
                <th>类别</th>
                <th class="num">金额</th>
                <th>凭据</th>
                <th>报销状态</th>
                <th>缺失凭据</th>
              </tr>
            </thead>
            <tbody>${data.rows.map(rowHtml).join('')}</tbody>
          </table>
        </div>`;
      results.querySelectorAll('tr[data-href]').forEach((row) => {
        const go = () => {
          location.hash = row.dataset.href;
        };
        row.addEventListener('click', go);
        row.addEventListener('keydown', (event) => {
          if (event.key === 'Enter') go();
        });
      });
    } catch (err) {
      summary.textContent = '';
      results.innerHTML = `<div class="error-card">${esc(err.message)}</div>`;
    }
  }

  form.addEventListener('submit', (event) => {
    event.preventDefault();
    if (!validateDates()) return;
    loadResults();
  });

  form.querySelector('[data-reset]').addEventListener('click', () => {
    form.reset();
    history.replaceState(null, '', '#/search');
    loadResults();
  });

  container.querySelector('[data-export]').addEventListener('click', async (event) => {
    if (!validateDates()) return;
    const button = event.currentTarget;
    button.disabled = true;
    try {
      const name = await exportCsv(buildParams());
      // 用户在“另存为”对话框里取消时不提示。
      if (!name) return;
      toast(`已导出 ${name}`, 'success');
    } catch (err) {
      toast(err.message, 'error');
    } finally {
      button.disabled = false;
    }
  });

  await loadResults();
}
