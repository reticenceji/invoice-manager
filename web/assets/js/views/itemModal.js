import { api } from '../api.js';
import {
  bindDateInputs,
  dateInputHtml,
  esc,
  formToObject,
  openModal,
  parseDateText,
  toast,
  todayLocal,
} from '../ui.js';

const STATUS_OPTIONS = [
  ['pending', '待报销'],
  ['submitted', '已提交'],
  ['reimbursed', '已报销'],
];

export function openItemModal({ projectId, item = null, categories, onSaved }) {
  const isEdit = Boolean(item);
  const categoryOptions = categories
    .map(
      (category) =>
        `<option value="${esc(category.id)}" ${category.id === item?.categoryId ? 'selected' : ''}>${esc(
          category.name,
        )}</option>`,
    )
    .join('');
  const statusOptions = STATUS_OPTIONS.map(
    ([value, label]) =>
      `<option value="${value}" ${
        (item?.reimburseStatus ?? 'pending') === value ? 'selected' : ''
      }>${label}</option>`,
  ).join('');

  const body = `
    <form class="form-grid">
      <label class="field span-2">
        <span>条目名称 *</span>
        <input name="title" maxlength="200" required value="${esc(item?.title ?? '')}" placeholder="例如：打车去紫金港" />
      </label>
      <label class="field">
        <span>类别</span>
        <select name="category_id">
          <option value="">未分类</option>
          ${categoryOptions}
        </select>
      </label>
      <label class="field">
        <span>发生日期 *</span>
        ${dateInputHtml({ name: 'expense_date', value: item?.expenseDate ?? todayLocal(), required: true })}
      </label>
      <label class="field">
        <span>金额（元）</span>
        <input
          name="amount"
          inputmode="decimal"
          placeholder="0.00"
          value="${item?.amountCents === null || item?.amountCents === undefined ? '' : (item.amountCents / 100).toFixed(2)}"
        />
      </label>
      <label class="field">
        <span>商户/收款方</span>
        <input name="payee" maxlength="200" value="${esc(item?.payee ?? '')}" placeholder="例如：滴滴出行" />
      </label>
      <label class="field">
        <span>发票号</span>
        <input name="invoice_no" maxlength="100" value="${esc(item?.invoiceNo ?? '')}" />
      </label>
      <label class="field">
        <span>报销状态</span>
        <select name="reimburse_status">${statusOptions}</select>
      </label>
      <label class="field">
        <span>报销截止日期（可选）</span>
        ${dateInputHtml({ name: 'deadline', value: item?.deadline ?? '' })}
      </label>
      <label class="field span-2">
        <span>备注</span>
        <textarea name="note" rows="2" maxlength="2000" placeholder="补充说明、同行人、发票备注等">${esc(
          item?.note ?? '',
        )}</textarea>
      </label>
      ${
        isEdit
          ? '<p class="muted small span-2">提示：修改类别不会自动改变已有凭据要求，可在条目展开区手动增删。</p>'
          : `<div class="span-2">
               <div class="field">
                 <span>凭据要求（默认来自类别模板，可调整）</span>
                 <div id="reqPreview" class="template-list"><span class="muted small">选择类别后显示</span></div>
               </div>
             </div>`
      }
    </form>`;

  const renderPreview = (root) => {
    if (isEdit) return;
    const form = root.querySelector('form');
    const wrap = form.querySelector('#reqPreview');
    if (!wrap) return;
    const category = categories.find((entry) => entry.id === form.elements.category_id.value);
    const requirements = category?.requirements ?? [];
    wrap.innerHTML =
      requirements.length === 0
        ? '<span class="muted small">该类别没有默认凭据要求，创建后可手动添加。</span>'
        : requirements
            .map(
              (req) => `
              <div class="req-pick">
                <input type="checkbox" id="inc-${esc(req.credentialTypeId)}" data-include value="${esc(
                  req.credentialTypeId,
                )}" checked />
                <label class="pick-name" for="inc-${esc(req.credentialTypeId)}">${esc(req.credentialName)}</label>
                <label class="check pick-required">
                  <input type="checkbox" data-required value="${esc(req.credentialTypeId)}" ${
                    req.required ? 'checked' : ''
                  } />
                  必需
                </label>
              </div>`,
            )
            .join('') +
          `<div class="req-pick">
             <span class="muted small">其他凭据</span>
             <input type="text" data-custom placeholder="自定义凭据名称，多个用逗号分隔" style="max-width: 320px" />
           </div>`;
  };

  openModal({
    title: isEdit ? '编辑条目' : '新增条目',
    body,
    wide: true,
    okText: isEdit ? '保存' : '创建',
    onMount: (root) => {
      bindDateInputs(root);
      renderPreview(root);
      const form = root.querySelector('form');
      form.elements.category_id.addEventListener('change', () => renderPreview(root));
    },
    onOk: async (form) => {
      const values = formToObject(form);
      if (!values.title) {
        toast('请填写条目名称', 'error');
        return false;
      }
      const expenseDate = parseDateText(values.expense_date);
      if (!expenseDate) {
        toast('发生日期格式应为 yyyy/mm/dd', 'error');
        return false;
      }
      const deadline = values.deadline ? parseDateText(values.deadline) : null;
      if (values.deadline && !deadline) {
        toast('报销截止日期格式应为 yyyy/mm/dd', 'error');
        return false;
      }
      if (!/^\d{1,7}(\.\d{1,2})?$/.test(values.amount.replace(/[¥￥\s,，]/g, '')) && values.amount !== '') {
        toast('金额格式不正确，最多两位小数', 'error');
        return false;
      }
      const payload = {
        title: values.title,
        category_id: values.category_id || null,
        expense_date: expenseDate,
        amount: values.amount,
        payee: values.payee,
        note: values.note,
        invoice_no: values.invoice_no,
        reimburse_status: values.reimburse_status,
        deadline,
      };

      if (!isEdit) {
        const requirements = [];
        form.querySelectorAll('[data-include]').forEach((checkbox) => {
          if (!checkbox.checked) return;
          const requiredBox = form.querySelector(
            `[data-required][value="${CSS.escape(checkbox.value)}"]`,
          );
          requirements.push({
            credential_type_id: checkbox.value,
            required: Boolean(requiredBox?.checked),
          });
        });
        const custom = form.querySelector('[data-custom]')?.value.trim();
        if (custom) {
          custom
            .split(/[,，、;；]/)
            .map((name) => name.trim())
            .filter(Boolean)
            .forEach((name) => requirements.push({ name, required: true }));
        }
        payload.requirements = requirements;
      }

      if (isEdit) {
        await api.patch(`/api/items/${encodeURIComponent(item.id)}`, payload);
        toast('条目已更新', 'success');
      } else {
        await api.post(`/api/projects/${encodeURIComponent(projectId)}/items`, payload);
        toast('条目已创建', 'success');
      }
      await onSaved?.();
    },
  });
}
