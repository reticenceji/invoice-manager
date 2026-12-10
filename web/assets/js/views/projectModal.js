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

export function openProjectModal({ project = null, onSaved }) {
  const isEdit = Boolean(project);
  const trip = tripDays(project?.startDate, project?.endDate);
  const body = `
    <form class="form-grid">
      <label class="field span-2">
        <span>项目名称 *</span>
        <input name="name" maxlength="100" required value="${esc(project?.name ?? '')}" placeholder="例如：杭州浙大出差" />
      </label>
      <label class="field">
        <span>开始日期 *</span>
        ${dateInputHtml({ name: 'start_date', value: project?.startDate ?? todayLocal(), required: true })}
      </label>
      <label class="field">
        <span>结束日期</span>
        ${dateInputHtml({ name: 'end_date', value: project?.endDate ?? '' })}
      </label>
      <label class="field span-2">
        <span>项目内容 *</span>
        <textarea name="content" rows="3" required maxlength="5000" placeholder="出差事由、目的地、同行人等">${esc(
          project?.content ?? '',
        )}</textarea>
      </label>
      <label class="field">
        <span>状态</span>
        <select name="status">
          <option value="active" ${project?.status === 'active' || !project ? 'selected' : ''}>进行中</option>
          <option value="done" ${project?.status === 'done' ? 'selected' : ''}>已完成</option>
          <option value="archived" ${project?.status === 'archived' ? 'selected' : ''}>已归档</option>
        </select>
      </label>
      <label class="field">
        <span>餐标报销天数</span>
        <input
          name="meal_days"
          type="number"
          min="0"
          max="3650"
          step="1"
          value="${project?.mealDaysCustom ?? ''}"
          placeholder="默认 ${trip} 天"
          autocomplete="off"
        />
        <small class="muted" data-meal-hint>留空则按出差天数（含首尾，当前 ${trip} 天）自动计算；填 0 表示不计餐补。</small>
      </label>
    </form>`;

  openModal({
    title: isEdit ? '编辑项目' : '新建项目',
    body,
    okText: isEdit ? '保存' : '创建',
    onMount: (root) => {
      bindDateInputs(root);
      const mealInput = root.querySelector('[name="meal_days"]');
      const startInput = root.querySelector('[name="start_date"]');
      const endInput = root.querySelector('[name="end_date"]');
      const hint = root.querySelector('[data-meal-hint]');
      const refreshHint = () => {
        const days = tripDays(parseDateText(startInput?.value), parseDateText(endInput?.value));
        if (mealInput) mealInput.placeholder = `默认 ${days} 天`;
        if (hint) hint.textContent = `留空则按出差天数（含首尾，当前 ${days} 天）自动计算；填 0 表示不计餐补。`;
      };
      startInput?.addEventListener('input', refreshHint);
      endInput?.addEventListener('input', refreshHint);
    },
    onOk: async (form) => {
      const values = formToObject(form);
      if (!values.name || !values.content) {
        toast('请填写项目名称和项目内容', 'error');
        return false;
      }
      const startDate = parseDateText(values.start_date);
      if (!startDate) {
        toast('开始日期格式应为 yyyy/mm/dd', 'error');
        return false;
      }
      const endDate = values.end_date ? parseDateText(values.end_date) : null;
      if (values.end_date && !endDate) {
        toast('结束日期格式应为 yyyy/mm/dd', 'error');
        return false;
      }
      if (endDate && endDate < startDate) {
        toast('结束日期不能早于开始日期', 'error');
        return false;
      }
      const rawMealDays = String(values.meal_days ?? '').trim();
      let mealDays = null;
      if (rawMealDays !== '') {
        const parsed = Number(rawMealDays);
        if (!Number.isInteger(parsed) || parsed < 0 || parsed > 3650) {
          toast('餐标报销天数应为 0-3650 的整数', 'error');
          return false;
        }
        mealDays = parsed;
      }
      const payload = {
        name: values.name,
        content: values.content,
        start_date: startDate,
        end_date: endDate,
        status: values.status,
        meal_days: mealDays,
      };
      if (isEdit) {
        await api.patch(`/api/projects/${encodeURIComponent(project.id)}`, payload);
        toast('项目已更新', 'success');
      } else {
        await api.post('/api/projects', payload);
        toast('项目已创建', 'success');
      }
      await onSaved?.();
    },
  });
}

/** 出差天数：含首尾；结束日期为空或无效时按 1 天计。 */
function tripDays(startDate, endDate) {
  if (!startDate) return 1;
  const start = Date.parse(`${startDate}T00:00:00Z`);
  const end = endDate ? Date.parse(`${endDate}T00:00:00Z`) : NaN;
  if (!Number.isFinite(start) || !Number.isFinite(end) || end < start) return 1;
  return Math.round((end - start) / 86400000) + 1;
}
