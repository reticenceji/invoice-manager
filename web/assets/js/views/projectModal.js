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
    </form>`;

  openModal({
    title: isEdit ? '编辑项目' : '新建项目',
    body,
    okText: isEdit ? '保存' : '创建',
    onMount: (root) => bindDateInputs(root),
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
      const payload = {
        name: values.name,
        content: values.content,
        start_date: startDate,
        end_date: endDate,
        status: values.status,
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
