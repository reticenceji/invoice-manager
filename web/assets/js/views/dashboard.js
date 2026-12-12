import { api } from '../api.js';
import { refreshMissingBadge } from '../state.js';
import {
  emptyState,
  esc,
  fmtMoney,
  isOverdue,
  reimburseBadge,
  todayLocal,
} from '../ui.js';

/** 金额里包含的餐饮补助提示；没有餐补时为空串。 */
function mealHint(mealCents, note = '') {
  return mealCents > 0 ? `，含餐饮补助 ${fmtMoney(mealCents)}${note}` : '';
}

export default async function render(container) {
  const data = await api.get('/api/dashboard');
  refreshMissingBadge();

  const summary = data.summary;
  const hasAnyProject = summary.activeProjects > 0 || data.recent.length > 0;
  const today = todayLocal();

  container.innerHTML = `
    <div class="page-head">
      <div>
        <h1>概览</h1>
        <p class="sub">${esc(today)} · 待补凭据的条目会集中显示在下方</p>
      </div>
      <div class="actions">
        <a class="btn" href="#/search">去搜索</a>
        <a class="btn primary" href="#/projects">＋ 新建项目</a>
      </div>
    </div>

    <div class="stat-grid">
      <div class="stat">
        <div class="label">待报销金额</div>
        <div class="value">${fmtMoney(summary.pendingAmountCents)}</div>
        <div class="hint">
          ${summary.pendingCount} 个条目待报销${mealHint(summary.pendingMealCents)}
        </div>
      </div>
      <div class="stat">
        <div class="label">待补凭据</div>
        <div class="value">${summary.missingItems}</div>
        <div class="hint">${summary.missingItems > 0 ? '有必需凭据尚未上传' : '全部凭据已齐备'}</div>
      </div>
      <div class="stat">
        <div class="label">进行中项目</div>
        <div class="value">${summary.activeProjects}</div>
        <div class="hint">可在项目中归档已完成项目</div>
      </div>
      <div class="stat">
        <div class="label">本月支出</div>
        <div class="value">${fmtMoney(summary.monthSpentCents)}</div>
        <div class="hint">
          ${esc(summary.month)} 发生日期合计${mealHint(summary.monthMealCents, '（按出差天数分摊）')}
        </div>
      </div>
    </div>

    ${
      data.overdue.length > 0
        ? `<div class="alert red"><div><strong>已逾期 ${data.overdue.length} 个条目</strong><ul class="alert-list">${data.overdue
            .map(
              (item) =>
                `<li><a href="#/projects/${esc(item.projectId)}?item=${esc(item.itemId)}">${esc(item.projectName)} · ${esc(
                  item.title,
                )}</a> <span class="small">截止 ${esc(item.deadline)}</span></li>`,
            )
            .join('')}</ul></div></div>`
        : ''
    }
    ${
      data.upcoming.length > 0
        ? `<div class="alert"><div><strong>7 天内到期 ${data.upcoming.length} 个条目</strong><ul class="alert-list">${data.upcoming
            .map(
              (item) =>
                `<li><a href="#/projects/${esc(item.projectId)}?item=${esc(item.itemId)}">${esc(item.projectName)} · ${esc(
                  item.title,
                )}</a> <span class="small">截止 ${esc(item.deadline)}</span></li>`,
            )
            .join('')}</ul></div></div>`
        : ''
    }

    <div class="card">
      <div class="card-head">
        <h2>待补凭据</h2>
        <span class="muted small">${summary.missingItems > 0 ? `共 ${summary.missingItems} 个条目` : '没有待补事项'}</span>
      </div>
      ${
        data.missingGroups.length === 0
          ? emptyState({
              title: hasAnyProject ? '凭据都齐了 🎉' : '还没有报销项目',
              hint: hasAnyProject ? '新增条目后，缺失的必需凭据会出现在这里。' : '先创建一个出差或报销项目，再添加条目。',
              action: hasAnyProject
                ? '<a class="btn" href="#/projects">去项目列表</a>'
                : '<a class="btn primary" href="#/projects">新建第一个项目</a>',
            })
          : data.missingGroups
              .map(
                (group) => `
                <div class="missing-group">
                  <div class="missing-group-head">
                    <a href="#/projects/${esc(group.projectId)}">${esc(group.projectName)}</a>
                    <span class="badge red">${group.items.length} 条待补</span>
                  </div>
                  <ul class="missing-list">
                    ${group.items
                      .map(
                        (item) => `
                        <li>
                          <a class="missing-item" href="#/projects/${esc(group.projectId)}?item=${esc(item.itemId)}">
                            ${esc(item.title)}
                          </a>
                          <span class="muted small">${esc(item.expenseDate)}</span>
                          <span class="num small">${fmtMoney(item.amountCents)}</span>
                          <span class="missing-chips">${item.missingNames
                            .map((name) => `<span class="badge red">缺 ${esc(name)}</span>`)
                            .join('')}</span>
                        </li>`,
                      )
                      .join('')}
                  </ul>
                </div>`,
              )
              .join('')
      }
    </div>

    <div class="card">
      <div class="card-head">
        <h2>最近条目</h2>
        <a class="small" href="#/search">查看全部</a>
      </div>
      ${
        data.recent.length === 0
          ? emptyState({ title: '还没有条目', hint: '进入项目后可以添加打车、住宿、餐饮等报销条目。' })
          : `<div class="table-wrap"><table>
              <thead><tr><th>日期</th><th>项目</th><th>条目</th><th class="num">金额</th><th>状态</th></tr></thead>
              <tbody>
                ${data.recent
                  .map(
                    (item) => `
                    <tr>
                      <td class="small muted">${esc(item.expenseDate)}</td>
                      <td><a href="#/projects/${esc(item.projectId)}">${esc(item.projectName)}</a></td>
                      <td>
                        <a href="#/projects/${esc(item.projectId)}?item=${esc(item.itemId)}">${esc(item.title)}</a>
                        ${item.deadline && isOverdue(item.deadline) ? '<span class="badge red">逾期</span>' : ''}
                      </td>
                      <td class="num">${fmtMoney(item.amountCents)}</td>
                      <td>${reimburseBadge(item.reimburseStatus ?? 'pending')}</td>
                    </tr>`,
                  )
                  .join('')}
              </tbody>
            </table></div>`
      }
    </div>
  `;
}
