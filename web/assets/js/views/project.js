import { api, exportProjectPdf, exportReimburseSummary, uploadAttachment } from '../api.js';
import { refreshBoot, refreshMissingBadge, state } from '../state.js';
import { attachmentChips, previewAttachment } from '../attachments.js';
import {
  confirmDialog,
  emptyState,
  esc,
  fmtMoney,
  isOverdue,
  openModal,
  progressBar,
  projectStatusBadge,
  reimburseBadge,
  toast,
} from '../ui.js';
import { openItemModal } from './itemModal.js';
import { openProjectModal } from './projectModal.js';

export default async function render(container, { params, query } = {}) {
  const projectId = params?.[0];
  const expanded = new Set();
  if (query?.get('item')) expanded.add(query.get('item'));
  let project = null;
  let summary = null;

  async function load() {
    project = (await api.get(`/api/projects/${encodeURIComponent(projectId)}`)).project;
    try {
      summary = await api.get(`/api/projects/${encodeURIComponent(projectId)}/reimburse-summary`);
    } catch {
      summary = null;
    }
  }

  function findItem(id) {
    return project.items.find((item) => item.id === id) ?? null;
  }

  function findRequirement(id) {
    for (const item of project.items) {
      const found = item.requirements.find((req) => req.id === id);
      if (found) return found;
    }
    return null;
  }

  function findAttachment(id) {
    for (const item of project.items) {
      const candidates = [
        ...item.requirements.flatMap((req) => req.attachments),
        ...item.otherAttachments,
      ];
      const found = candidates.find((att) => att.id === id);
      if (found) return found;
    }
    return project.attachments.find((att) => att.id === id) ?? null;
  }

  function requirementRow(item, req) {
    return `
      <div
        class="req-row ${req.satisfied ? 'is-satisfied' : ''}"
        data-req-row="${esc(req.id)}"
        data-item="${esc(item.id)}"
        data-cred-type="${esc(req.credentialTypeId)}"
      >
        <div class="req-name">
          <span class="dot ${req.satisfied ? 'ok' : ''}"></span>
          <span>${esc(req.credentialName)}</span>
          ${req.required ? '<span class="badge red">必需</span>' : '<span class="badge gray">可选</span>'}
        </div>
        <div class="req-files">
          ${attachmentChips(req.attachments)}
          <label class="btn sm ghost upload-label">
            上传文件
            <input
              type="file"
              hidden
              data-upload-req
              data-item="${esc(item.id)}"
              data-cred-type="${esc(req.credentialTypeId)}"
            />
          </label>
        </div>
        <div class="req-actions">
          <label class="check">
            <input type="checkbox" data-manual-satisfied ${req.satisfiedManual ? 'checked' : ''} />
            标记齐备
          </label>
          <button class="btn sm ghost" data-toggle-required="${esc(req.id)}">
            ${req.required ? '设为可选' : '设为必需'}
          </button>
          <button class="btn sm ghost danger-text" data-delete-req="${esc(req.id)}">删除</button>
        </div>
      </div>`;
  }

  function requirementsPanel(item) {
    const missingRequired = item.requirements.filter((req) => req.required && !req.satisfied);
    return `
      <div class="req-panel" data-panel-item="${esc(item.id)}">
        <div class="req-panel-head">
          <h3>凭据清单</h3>
          <span class="muted small">${
            item.requirements.length === 0
              ? '还没有凭据要求'
              : item.ready
                ? '✓ 凭据已齐备'
                : `还差 ${missingRequired.length} 项必需凭据`
          }</span>
          <button class="btn sm ghost" data-add-req="${esc(item.id)}">＋ 添加凭据要求</button>
        </div>
        ${item.requirements.map((req) => requirementRow(item, req)).join('')}
        ${
          item.otherAttachments.length > 0
            ? `<div class="other-attachments">
                 <div class="muted small">其他附件（未关联凭据要求）</div>
                 <div class="req-files" style="margin-top: 6px">${attachmentChips(item.otherAttachments)}</div>
               </div>`
            : ''
        }
      </div>`;
  }

  function summaryCard() {
    if (!summary) return '';
    const rows = summary.rows
      .map(
        (row) => `
        <tr>
          <td>${esc(row.label)}. ${esc(row.name)}${
            row.kind === 'meal'
              ? ` <span class="muted small">（${fmtMoney(row.mealRateCents)}/天）</span>`
              : row.countMode === 'days'
                ? ' <span class="muted small">（按天数）</span>'
                : ''
          }</td>
          <td class="num">${row.countMode === 'days' ? `${row.nights} 天` : row.itemCount}</td>
          <td class="num">${fmtMoney(row.totalCents)}</td>
        </tr>`,
      )
      .join('');
    const unclassifiedRow =
      summary.unclassified.itemCount > 0
        ? `<tr class="muted">
             <td>未分类</td>
             <td class="num">${summary.unclassified.itemCount}</td>
             <td class="num">${fmtMoney(summary.unclassified.totalCents)}</td>
           </tr>`
        : '';
    const hint =
      summary.unclassified.itemCount > 0
        ? `<p class="muted small" style="margin: 10px 0 0">有 ${summary.unclassified.itemCount} 个条目未设置报销分类（合计 ${fmtMoney(
            summary.unclassified.totalCents,
          )}），可在编辑条目时选择，或<button class="btn sm ghost" data-auto-classify style="margin-left: 4px">按类别一键归类</button>。</p>`
        : '<p class="muted small" style="margin: 10px 0 0">单据数量为各分类下的条目数；住宿费按天数统计（每个条目默认 1 晚，可在编辑条目时修改）。</p>';
    const mealHint = `<p class="muted small" style="margin: 6px 0 0">餐饮补助按项目 ${summary.meal.days} 天 × ${fmtMoney(
      summary.meal.rateCents,
    )}/天 计算，天数默认跟随出差天数，可在编辑项目时调整或填 0 关闭。</p>`;
    const mealBreakdown =
      summary.total.mealCents > 0
        ? `<p class="muted small" style="margin: 8px 0 0">合计 = 条目 ${fmtMoney(
            summary.total.itemsTotalCents,
          )} + 餐饮补助 ${fmtMoney(summary.total.mealCents)}（${summary.meal.days} 天 × ${fmtMoney(
            summary.meal.rateCents,
          )}/天）</p>`
        : '';
    const mismatch = summary.total.matchesProjectTotal === false;
    const diffCents = Math.abs(summary.total.totalCents - (summary.total.projectTotalCents ?? 0));
    const mismatchWarning = mismatch
      ? `<p class="small danger-text" style="margin: 8px 0 0">
          ⚠ 合计与项目总金额不一致：汇总合计 ${fmtMoney(summary.total.totalCents)}，项目总金额 ${fmtMoney(
            summary.total.projectTotalCents,
          )}（相差 ${fmtMoney(diffCents)}）。请检查数据是否完整。
        </p>`
      : '';
    return `
      <div class="card">
        <div class="card-head">
          <h2>报销汇总</h2>
          <div class="actions">
            <button class="btn sm" data-export-summary title="导出分类汇总表（CSV，Excel 可直接打开）">导出汇总 CSV</button>
          </div>
        </div>
        <div class="table-wrap">
          <table>
            <thead>
              <tr>
                <th>分类</th>
                <th class="num">单据数量 / 天数</th>
                <th class="num">申报金额</th>
              </tr>
            </thead>
            <tbody>
              ${rows}
              ${unclassifiedRow}
              <tr${mismatch ? ' class="danger-text"' : ''}>
                <td><b>合计</b></td>
                <td class="num">${summary.total.itemCount}</td>
                <td class="num"><b>${fmtMoney(summary.total.totalCents)}</b></td>
              </tr>
            </tbody>
          </table>
        </div>
        <p class="muted small" style="margin: 8px 0 0">
          合计金额（大写）：${esc(summary.total.totalAmountWords || '零元整')}${
            mismatch ? ' <span class="danger-text">（与项目总金额不一致）</span>' : ''
          }
        </p>
        ${mealBreakdown}
        ${mismatchWarning}
        ${hint}
        ${mealHint}
      </div>`;
  }

  function itemRow(item) {
    const open = expanded.has(item.id);
    const payeeLine = [item.payee, item.invoiceNo ? `发票号 ${item.invoiceNo}` : ''].filter(Boolean).join(' · ');
    return `
      <tr class="item-row" data-item-id="${esc(item.id)}">
        <td class="small muted">${esc(item.expenseDate)}</td>
        <td>
          <div class="item-title">
            <a href="#/projects/${esc(project.id)}?item=${esc(item.id)}">${esc(item.title)}</a>
          </div>
          <div class="muted small">${esc(payeeLine || '—')}</div>
        </td>
        <td class="small">${esc(item.categoryName || '未分类')}</td>
        <td class="num">${fmtMoney(item.amountCents)}</td>
        <td>
          <div class="req-progress">
            ${progressBar(item.reqDone, item.reqRequired)}
            ${
              item.ready
                ? '<span class="badge green">齐备</span>'
                : item.reqRequired > 0
                  ? `<span class="badge red">缺 ${item.reqRequired - item.reqDone}</span>`
                  : ''
            }
          </div>
        </td>
        <td>
          ${reimburseBadge(item.reimburseStatus)}
          ${
            item.deadline
              ? `<div class="small ${isOverdue(item.deadline) ? 'danger-text' : 'muted'}">截止 ${esc(item.deadline)}${
                  isOverdue(item.deadline) ? ' · 已逾期' : ''
                }</div>`
              : ''
          }
        </td>
        <td class="row-actions">
          <button class="btn sm ghost" data-edit-item="${esc(item.id)}">编辑</button>
          <button class="btn sm ghost danger-text" data-delete-item="${esc(item.id)}">删除</button>
          <button class="btn sm ghost" data-toggle-item="${esc(item.id)}">${open ? '收起' : '凭据'}</button>
        </td>
      </tr>
      ${
        open
          ? `<tr class="expand-row"><td colspan="7">${requirementsPanel(item)}</td></tr>`
          : ''
      }`;
  }

  function pageHtml() {
    return `
      <div class="breadcrumb"><a href="#/projects">项目</a> / ${esc(project.name)}</div>

      <div class="page-head">
        <div>
          <h1>${esc(project.name)} ${projectStatusBadge(project.status)}</h1>
          <div class="project-meta">
            <span>${esc(project.startDate)} ~ ${esc(project.endDate || '未定')}</span>
            <span>·</span>
            <span>${project.itemCount} 个条目</span>
            <span>·</span>
            <span>合计 ${fmtMoney(project.totalCents)}</span>
          </div>
        </div>
        <div class="actions">
          <button class="btn" data-export-pdf title="把所有凭据附件合并成一个 PDF；图片每个一页，PDF 保留原页数">导出全部材料 PDF</button>
          <button class="btn" data-edit-project>编辑项目</button>
          <button class="btn ghost danger-text" data-delete-project>删除项目</button>
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <h2>项目信息</h2>
          <div class="req-progress">
            ${progressBar(project.requiredDone, project.requiredTotal)}
            ${
              project.missingRequired > 0
                ? `<span class="badge red">缺 ${project.missingRequired}</span>`
                : '<span class="badge green">凭据齐备</span>'
            }
          </div>
        </div>
        <p class="project-content">${esc(project.content) || '<span class="muted">（无内容说明）</span>'}</p>
        <div class="summary-line">
          <span>总金额 <b>${fmtMoney(project.totalCents)}</b>${
            project.missingAmountCount > 0 ? `（${project.missingAmountCount} 条未填）` : ''
          }</span>
          ${
            project.mealCents > 0
              ? `<span>餐饮补助 <b>${fmtMoney(project.mealCents)}</b>（${project.mealDays} 天 × ${fmtMoney(
                  project.mealRateCents,
                )}/天）</span>`
              : ''
          }
          <span>凭据齐备条目 <b>${project.readyItems}/${project.itemCount}</b></span>
          <span>待补必需凭据 <b>${project.missingRequired}</b> 项</span>
        </div>
        <div class="other-attachments">
          <div class="card-head" style="margin-bottom: 8px">
            <h3 class="small">项目附件（审批单、汇总单等）</h3>
            <label class="btn sm ghost upload-label">
              上传附件
              <input type="file" hidden multiple data-upload-project />
            </label>
          </div>
          <div class="req-files">${attachmentChips(project.attachments)}</div>
        </div>
      </div>

      ${summaryCard()}

      <div class="card">
        <div class="card-head">
          <h2>报销条目</h2>
          <div class="actions">
            ${
              project.items.length > 0
                ? `<button class="btn sm" data-bulk-status="submitted" title="把所有待报销条目标记为已提交">全部提交</button>
                   <button class="btn sm" data-bulk-status="reimbursed" title="把所有未报销条目标记为已报销">全部报销</button>`
                : ''
            }
            <button class="btn primary" data-add-item>＋ 新增条目</button>
          </div>
        </div>
        ${
          project.items.length === 0
            ? emptyState({
                title: '还没有报销条目',
                hint: '添加打车、住宿、餐饮等条目，选择类别后会自动带出所需凭据。',
                action: '<button class="btn primary" data-add-item>＋ 新增条目</button>',
              })
            : `<div class="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>日期</th>
                      <th>条目 / 商户</th>
                      <th>类别</th>
                      <th class="num">金额</th>
                      <th>凭据</th>
                      <th>报销状态</th>
                      <th></th>
                    </tr>
                  </thead>
                  <tbody>${project.items.map(itemRow).join('')}</tbody>
                </table>
              </div>`
        }
      </div>`;
  }

  function paint() {
    container.innerHTML = pageHtml();
    bind();
  }

  function toggleItem(id) {
    if (expanded.has(id)) expanded.delete(id);
    else expanded.add(id);
    paint();
  }

  async function uploadFile(file, pathname) {
    if (!file) return;
    const limitMB = state.boot?.maxUploadMB ?? 50;
    if (file.size > limitMB * 1024 * 1024) {
      toast(`文件超过 ${limitMB}MB 上限`, 'error');
      return;
    }
    try {
      await uploadAttachment(pathname, file);
      toast('附件已上传', 'success');
      await reloadAndPaint();
    } catch (err) {
      toast(err.message, 'error');
    }
  }

  async function exportAllMaterials(button) {
    if (button.disabled) return;
    const label = button.textContent;
    button.disabled = true;
    button.textContent = '正在生成 PDF…';
    try {
      const result = await exportProjectPdf(project.id);
      // 用户在“另存为”对话框里取消时不提示。
      if (!result) return;
      toast(`已导出 ${result.pageCount} 页 PDF`, 'success');
      if (result.skippedCount > 0) {
        const more = result.skippedCount > result.skipped.length ? ' 等' : '';
        toast(
          `有 ${result.skippedCount} 个附件格式不支持，未包含在 PDF 中：${result.skipped.join('、')}${more}`,
          'error',
          8000,
        );
      }
    } catch (err) {
      toast(err.message, 'error', 6000);
    } finally {
      button.disabled = false;
      button.textContent = label;
    }
  }

  async function openAddRequirement(itemId) {
    const item = findItem(itemId);
    if (!item) return;
    try {
      await refreshBoot();
    } catch {
      /* 使用现有基础数据继续 */
    }
    const used = new Set(item.requirements.map((req) => req.credentialTypeId));
    const options = state.boot.credentialTypes
      .filter((type) => !used.has(type.id))
      .map((type) => `<option value="${esc(type.id)}">${esc(type.name)}</option>`)
      .join('');
    openModal({
      title: '添加凭据要求',
      body: `
        <form class="form-grid">
          <label class="field span-2">
            <span>选择已有凭据类型</span>
            <select name="credential_type_id">
              <option value="">— 在下方自定义 —</option>
              ${options}
            </select>
          </label>
          <label class="field span-2">
            <span>或输入新的凭据名称</span>
            <input name="custom_name" maxlength="60" placeholder="例如：电子签收单" />
          </label>
          <label class="check span-2">
            <input type="checkbox" name="required" checked />
            必需凭据（未齐备时条目会显示“待补”）
          </label>
        </form>`,
      onOk: async (form) => {
        const values = formToObject(form);
        if (!values.credential_type_id && !values.custom_name) {
          toast('请选择凭据类型或输入凭据名称', 'error');
          return false;
        }
        const payload = values.custom_name
          ? { name: values.custom_name, required: values.required }
          : { credential_type_id: values.credential_type_id, required: values.required };
        await api.post(`/api/items/${encodeURIComponent(itemId)}/requirements`, payload);
        toast('已添加凭据要求', 'success');
        await reloadAndPaint();
      },
    });
  }

  function bind() {
    container.querySelectorAll('[data-add-item]').forEach((button) => {
      button.addEventListener('click', () => {
        openItemModal({
          projectId: project.id,
          categories: state.boot.categories,
          reimburseCategories: state.boot.reimbursementCategories ?? [],
          onSaved: reloadAndPaint,
        });
      });
    });

    container.querySelectorAll('[data-bulk-status]').forEach((button) => {
      button.addEventListener('click', async () => {
        const status = button.dataset.bulkStatus;
        const label = status === 'submitted' ? '全部提交' : '全部报销';
        const affected =
          status === 'submitted'
            ? project.items.filter((item) => item.reimburseStatus === 'pending').length
            : project.items.filter((item) => item.reimburseStatus !== 'reimbursed').length;
        if (affected === 0) {
          toast(status === 'submitted' ? '没有待报销的条目' : '所有条目都已是“已报销”', 'info');
          return;
        }
        const confirmed = await confirmDialog({
          title: label,
          message:
            status === 'submitted'
              ? `将把 ${affected} 个「待报销」条目标记为「已提交」，已提交/已报销的条目不变。`
              : `将把 ${affected} 个条目标记为「已报销」（待报销和已提交的都会更新）。`,
          okText: label,
          danger: false,
        });
        if (!confirmed) return;
        try {
          const data = await api.post(`/api/projects/${encodeURIComponent(project.id)}/bulk-status`, {
            status,
          });
          toast(`已更新 ${data.updated} 个条目`, 'success');
          await reloadAndPaint();
        } catch (err) {
          toast(err.message, 'error');
        }
      });
    });

    container.querySelectorAll('[data-edit-item]').forEach((button) => {
      button.addEventListener('click', () => {
        const item = findItem(button.dataset.editItem);
        if (!item) return;
        openItemModal({
          projectId: project.id,
          item,
          categories: state.boot.categories,
          reimburseCategories: state.boot.reimbursementCategories ?? [],
          onSaved: reloadAndPaint,
        });
      });
    });

    container.querySelectorAll('[data-delete-item]').forEach((button) => {
      button.addEventListener('click', async () => {
        const item = findItem(button.dataset.deleteItem);
        if (!item) return;
        const confirmed = await confirmDialog({
          title: '删除条目',
          message: `确定删除条目「${item.title}」吗？其凭据要求与 ${item.attachmentCount} 个附件会一并删除。`,
          okText: '删除条目',
        });
        if (!confirmed) return;
        try {
          await api.del(`/api/items/${encodeURIComponent(item.id)}`);
          toast('条目已删除', 'success');
          await reloadAndPaint();
        } catch (err) {
          toast(err.message, 'error');
        }
      });
    });

    container.querySelectorAll('[data-toggle-item]').forEach((button) => {
      button.addEventListener('click', (event) => {
        event.stopPropagation();
        toggleItem(button.dataset.toggleItem);
      });
    });

    container.querySelectorAll('tr.item-row').forEach((row) => {
      row.addEventListener('click', (event) => {
        if (event.target.closest('button, a, input, label')) return;
        toggleItem(row.dataset.itemId);
      });
    });

    container.querySelectorAll('[data-export-pdf]').forEach((button) => {
      button.addEventListener('click', () => exportAllMaterials(button));
    });

    container.querySelectorAll('[data-auto-classify]').forEach((button) => {
      button.addEventListener('click', async () => {
        if (button.disabled) return;
        button.disabled = true;
        try {
          const data = await api.post(`/api/projects/${encodeURIComponent(project.id)}/auto-classify`);
          toast(
            data.updated > 0
              ? `已按类别归类 ${data.updated} 个条目（${data.total - data.updated} 个无法自动识别，可手动设置）`
              : '没有能自动归类的条目，请在编辑条目时手动选择',
            data.updated > 0 ? 'success' : 'info',
            6000,
          );
          await reloadAndPaint();
        } catch (err) {
          toast(err.message, 'error');
          button.disabled = false;
        }
      });
    });

    container.querySelectorAll('[data-export-summary]').forEach((button) => {
      button.addEventListener('click', async () => {
        if (button.disabled) return;
        button.disabled = true;
        try {
          const filename = await exportReimburseSummary(project.id);
          if (filename) toast(`已导出：${filename}`, 'success');
        } catch (err) {
          toast(err.message, 'error', 6000);
        } finally {
          button.disabled = false;
        }
      });
    });

    container.querySelectorAll('[data-edit-project]').forEach((button) => {
      button.addEventListener('click', () => {
        openProjectModal({ project, onSaved: reloadAndPaint });
      });
    });

    container.querySelectorAll('[data-delete-project]').forEach((button) => {
      button.addEventListener('click', async () => {
        const confirmed = await confirmDialog({
          title: '删除项目',
          message: `确定删除项目「${project.name}」吗？${project.itemCount} 个条目及所有附件会被一并删除，且无法恢复。`,
          okText: '删除项目',
        });
        if (!confirmed) return;
        try {
          await api.del(`/api/projects/${encodeURIComponent(project.id)}`);
          toast('项目已删除', 'success');
          location.hash = '#/projects';
        } catch (err) {
          toast(err.message, 'error');
        }
      });
    });

    container.querySelectorAll('[data-upload-req]').forEach((input) => {
      input.addEventListener('change', async () => {
        const file = input.files?.[0];
        if (!file) return;
        await uploadFile(
          file,
          `/api/items/${encodeURIComponent(input.dataset.item)}/attachments?credential_type_id=${encodeURIComponent(
            input.dataset.credType,
          )}`,
        );
      });
    });

    const projectUpload = container.querySelector('[data-upload-project]');
    projectUpload?.addEventListener('change', async () => {
      const files = [...(projectUpload.files ?? [])];
      for (const file of files) {
        await uploadFile(file, `/api/projects/${encodeURIComponent(project.id)}/attachments`);
      }
    });

    container.querySelectorAll('[data-req-row]').forEach((row) => {
      row.addEventListener('dragover', (event) => {
        event.preventDefault();
        row.classList.add('dragover');
      });
      row.addEventListener('dragleave', () => row.classList.remove('dragover'));
      row.addEventListener('drop', async (event) => {
        event.preventDefault();
        row.classList.remove('dragover');
        const file = event.dataTransfer?.files?.[0];
        if (!file) return;
        await uploadFile(
          file,
          `/api/items/${encodeURIComponent(row.dataset.item)}/attachments?credential_type_id=${encodeURIComponent(
            row.dataset.credType,
          )}`,
        );
      });
    });

    container.querySelectorAll('[data-preview-att]').forEach((button) => {
      button.addEventListener('click', (event) => {
        event.stopPropagation();
        const attachment = findAttachment(button.dataset.previewAtt);
        if (attachment) previewAttachment(attachment);
      });
    });

    container.querySelectorAll('[data-delete-att]').forEach((button) => {
      button.addEventListener('click', async (event) => {
        event.stopPropagation();
        const attachment = findAttachment(button.dataset.deleteAtt);
        if (!attachment) return;
        const confirmed = await confirmDialog({
          title: '删除附件',
          message: `确定删除附件「${attachment.filename}」吗？`,
          okText: '删除附件',
        });
        if (!confirmed) return;
        try {
          await api.del(`/api/attachments/${encodeURIComponent(attachment.id)}`);
          toast('附件已删除', 'success');
          await reloadAndPaint();
        } catch (err) {
          toast(err.message, 'error');
        }
      });
    });

    container.querySelectorAll('[data-manual-satisfied]').forEach((checkbox) => {
      checkbox.addEventListener('change', async () => {
        const row = checkbox.closest('[data-req-row]');
        try {
          await api.patch(`/api/requirements/${encodeURIComponent(row.dataset.reqRow)}`, {
            satisfied_manual: checkbox.checked,
          });
          await reloadAndPaint();
        } catch (err) {
          checkbox.checked = !checkbox.checked;
          toast(err.message, 'error');
        }
      });
    });

    container.querySelectorAll('[data-toggle-required]').forEach((button) => {
      button.addEventListener('click', async () => {
        const requirement = findRequirement(button.dataset.toggleRequired);
        if (!requirement) return;
        try {
          await api.patch(`/api/requirements/${encodeURIComponent(requirement.id)}`, {
            required: !requirement.required,
          });
          await reloadAndPaint();
        } catch (err) {
          toast(err.message, 'error');
        }
      });
    });

    container.querySelectorAll('[data-delete-req]').forEach((button) => {
      button.addEventListener('click', async () => {
        const requirement = findRequirement(button.dataset.deleteReq);
        if (!requirement) return;
        const confirmed = await confirmDialog({
          title: '删除凭据要求',
          message: `确定删除「${requirement.credentialName}」这个凭据要求吗？已上传的附件会保留在“其他附件”中。`,
          okText: '删除要求',
        });
        if (!confirmed) return;
        try {
          await api.del(`/api/requirements/${encodeURIComponent(requirement.id)}`);
          toast('凭据要求已删除', 'success');
          await reloadAndPaint();
        } catch (err) {
          toast(err.message, 'error');
        }
      });
    });

    container.querySelectorAll('[data-add-req]').forEach((button) => {
      button.addEventListener('click', () => openAddRequirement(button.dataset.addReq));
    });
  }

  async function reloadAndPaint() {
    const scroll = window.scrollY;
    await load();
    paint();
    requestAnimationFrame(() => window.scrollTo({ top: scroll }));
    refreshMissingBadge();
  }

  await load();
  paint();
}
