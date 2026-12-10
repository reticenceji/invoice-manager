import { api } from '../api.js';
import { refreshMissingBadge } from '../state.js';
import { confirmDialog, esc, fmtMoney, projectStatusBadge, progressBar, toast } from '../ui.js';
import { openProjectModal } from './projectModal.js';

const FILTERS = [
  { value: '', label: '全部' },
  { value: 'active', label: '进行中' },
  { value: 'done', label: '已完成' },
  { value: 'archived', label: '已归档' },
];

export default async function render(container, { query } = {}) {
  const status = query?.get('status') || '';
  const data = await api.get(`/api/projects${status ? `?status=${encodeURIComponent(status)}` : ''}`);
  const projects = data.projects;
  const hasFilter = Boolean(status);

  const reload = () => render(container, { query });

  container.innerHTML = `
    <div class="page-head">
      <div>
        <h1>项目</h1>
        <p class="sub">按出差/报销事项归集条目，每个条目有独立的凭据清单</p>
      </div>
      <div class="actions">
        <button class="btn primary" data-new-project>＋ 新建项目</button>
      </div>
    </div>

    <div class="toolbar">
      <div class="pill-group">
        ${FILTERS.map(
          (filter) => `
          <a class="pill ${status === filter.value ? 'active' : ''}" href="#/projects${
            filter.value ? `?status=${filter.value}` : ''
          }">${filter.label}</a>`,
        ).join('')}
      </div>
      <span class="muted small">共 ${projects.length} 个项目</span>
    </div>

    <div class="card">
      ${
        projects.length === 0
          ? `<div class="empty">
               <h3>${hasFilter ? '没有符合条件的项目' : '还没有项目'}</h3>
               <p>${hasFilter ? '换一个状态筛选试试。' : '创建一个出差或报销项目，例如「杭州浙大出差」，再添加打车、住宿等条目。'}</p>
               ${
                 hasFilter
                   ? '<a class="btn" href="#/projects">查看全部项目</a>'
                   : '<button class="btn primary" data-new-project>＋ 新建第一个项目</button>'
               }
             </div>`
          : `<div class="table-wrap">
              <table>
                <thead>
                  <tr>
                    <th>项目</th>
                    <th>时间</th>
                    <th class="num">条目</th>
                    <th class="num">金额</th>
                    <th>凭据进度</th>
                    <th>状态</th>
                    <th></th>
                  </tr>
                </thead>
                <tbody>
                  ${projects
                    .map(
                      (project) => `
                      <tr>
                        <td>
                          <div class="item-title"><a href="#/projects/${esc(project.id)}">${esc(project.name)}</a></div>
                          <div class="muted small">${esc(project.content).slice(0, 64)}${
                            project.content.length > 64 ? '…' : ''
                          }</div>
                        </td>
                        <td class="small muted">${esc(project.startDate)} ~ ${esc(project.endDate || '未定')}</td>
                        <td class="num">${project.itemCount}</td>
                        <td class="num">
                          ${fmtMoney(project.totalCents)}
                          ${
                            project.mealCents > 0
                              ? `<div class="small muted">含餐补 ${fmtMoney(project.mealCents)}</div>`
                              : ''
                          }
                          ${
                            project.missingAmountCount > 0
                              ? `<div class="small muted">${project.missingAmountCount} 条未填金额</div>`
                              : ''
                          }
                        </td>
                        <td>
                          <div class="req-progress">
                            ${progressBar(project.requiredDone, project.requiredTotal)}
                            ${project.missingRequired > 0 ? `<span class="badge red">缺 ${project.missingRequired}</span>` : ''}
                          </div>
                        </td>
                        <td>${projectStatusBadge(project.status)}</td>
                        <td class="row-actions">
                          <button class="btn sm ghost" data-edit-project="${esc(project.id)}">编辑</button>
                          <button class="btn sm ghost danger-text" data-delete-project="${esc(project.id)}">删除</button>
                        </td>
                      </tr>`,
                    )
                    .join('')}
                </tbody>
              </table>
            </div>`
      }
    </div>
  `;

  container.querySelectorAll('[data-new-project]').forEach((button) => {
    button.addEventListener('click', () => {
      openProjectModal({ onSaved: reload });
    });
  });

  container.querySelectorAll('[data-edit-project]').forEach((button) => {
    button.addEventListener('click', () => {
      const project = projects.find((entry) => entry.id === button.dataset.editProject);
      if (project) openProjectModal({ project, onSaved: reload });
    });
  });

  container.querySelectorAll('[data-delete-project]').forEach((button) => {
    button.addEventListener('click', async () => {
      const project = projects.find((entry) => entry.id === button.dataset.deleteProject);
      if (!project) return;
      const confirmed = await confirmDialog({
        title: '删除项目',
        message: `确定删除项目「${project.name}」吗？项目下的 ${project.itemCount} 个条目及所有附件会被一并删除，且无法恢复。`,
        okText: '删除项目',
      });
      if (!confirmed) return;
      try {
        await api.del(`/api/projects/${encodeURIComponent(project.id)}`);
        toast('项目已删除', 'success');
        await refreshMissingBadge();
        await reload();
      } catch (err) {
        toast(err.message, 'error');
      }
    });
  });
}
