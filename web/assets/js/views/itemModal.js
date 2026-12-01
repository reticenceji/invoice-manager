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

/** 与服务端一致的报销分类自动归类：按类别 + 标题/商户关键词猜测。 */
function suggestReimburseCategory(reimburseCategories, categories, categoryId, title, payee) {
  const text = `${title ?? ''} ${payee ?? ''}`;
  const find = (name) => reimburseCategories?.find((rc) => rc.name === name)?.id ?? '';
  if (/行李|托运/.test(text)) return find('行李托运费');
  if (/退票|改签|保险/.test(text)) return find('保险费/退票费');
  const categoryName = categories?.find((category) => category.id === categoryId)?.name ?? '';
  if (categoryName === '打车') return find('市内交通费');
  if (categoryName === '住宿') return find('住宿费');
  if (categoryName === '火车/飞机') {
    return /飞机|航班|机票|航空/.test(text) ? find('飞机票') : find('车、船票');
  }
  return '';
}

export function openItemModal({ projectId, item = null, categories, reimburseCategories = [], onSaved }) {
  const isEdit = Boolean(item);
  const categoryOptions = categories
    .map(
      (category) =>
        `<option value="${esc(category.id)}" ${category.id === item?.categoryId ? 'selected' : ''}>${esc(
          category.name,
        )}</option>`,
    )
    .join('');
  const reimburseOptions = reimburseCategories
    .map((rc) => `<option value="${esc(rc.id)}">${esc(rc.name)}${rc.countMode === 'days' ? '（按天数）' : ''}</option>`)
    .join('');
  const initialReimburseId =
    item?.reimburseCategoryId ??
    suggestReimburseCategory(
      reimburseCategories,
      categories,
      item?.categoryId ?? '',
      item?.title ?? '',
      item?.payee ?? '',
    );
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
        <span>报销分类（汇总表用）</span>
        <select name="reimburse_category_id">
          <option value="">未分类</option>
          ${reimburseOptions}
        </select>
      </label>
      <label class="field" data-nights-field hidden>
        <span>天数（晚数）</span>
        <input name="nights" inputmode="numeric" value="${item?.nights ?? 1}" placeholder="默认 1" />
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
      const reimburseSelect = form.elements.reimburse_category_id;
      reimburseSelect.value = initialReimburseId || '';
      const updateNights = () => {
        const rc = reimburseCategories.find((entry) => entry.id === reimburseSelect.value);
        form.querySelector('[data-nights-field]').hidden = rc?.countMode !== 'days';
      };
      let reimburseTouched = false;
      reimburseSelect.addEventListener('change', () => {
        reimburseTouched = true;
        updateNights();
      });
      updateNights();
      form.elements.category_id.addEventListener('change', () => {
        renderPreview(root);
        // 没有手动改过报销分类时，跟随类别自动建议。
        if (!isEdit && !reimburseTouched) {
          reimburseSelect.value = suggestReimburseCategory(
            reimburseCategories,
            categories,
            form.elements.category_id.value,
            form.elements.title.value,
            form.elements.payee.value,
          );
        }
        updateNights();
      });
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
      const selectedReimburse = reimburseCategories.find((entry) => entry.id === values.reimburse_category_id);
      const nights =
        selectedReimburse?.countMode === 'days' ? Number(values.nights === '' ? 1 : values.nights) : null;
      if (nights !== null && (!Number.isInteger(nights) || nights < 1 || nights > 999)) {
        toast('天数应为 1-999 的整数', 'error');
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
        reimburse_category_id: values.reimburse_category_id || null,
        nights,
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
