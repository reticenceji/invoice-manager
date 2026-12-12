import { fetchAttachmentBlob, saveAttachment } from './api.js';
import { esc, fmtBytes, openModal, toast } from './ui.js';

export function attachmentChips(attachments, { deletable = true } = {}) {
  if (!attachments || attachments.length === 0) {
    return '<span class="muted small">尚未上传文件</span>';
  }
  return attachments
    .map(
      (att) => `
      <span class="chip" title="${esc(att.filename)}（${fmtBytes(att.sizeBytes)}）">
        <button type="button" class="chip-name" data-preview-att="${esc(att.id)}">📎 ${esc(att.filename)}</button>
        ${
          deletable
            ? `<button type="button" class="chip-x" data-delete-att="${esc(att.id)}" title="删除附件">✕</button>`
            : ''
        }
      </span>`,
    )
    .join('');
}

export async function previewAttachment(attachment) {
  let objectUrl = null;
  openModal({
    title: attachment.filename,
    wide: true,
    hideFooter: true,
    body: '<p class="muted">正在加载附件…</p>',
    onClose: () => {
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    },
  });
  try {
    const blob = await fetchAttachmentBlob(attachment.id, attachment.mime);
    objectUrl = URL.createObjectURL(blob);
    const body = document.querySelector('#modal-root .modal-body');
    if (!body) return;
    const mime = attachment.mime || '';
    // 桌面应用里用系统“另存为”对话框保存原文件。
    const save = `<div class="preview-actions"><button type="button" class="btn sm" data-save-att>保存原文件</button></div>`;
    if (mime.startsWith('image/') && !mime.includes('svg')) {
      body.innerHTML = `<div class="preview-wrap"><img class="preview-image" src="${objectUrl}" alt="${esc(
        attachment.filename,
      )}"></div>${save}`;
    } else if (mime === 'application/pdf') {
      body.innerHTML = `<iframe class="preview-pdf" src="${objectUrl}" title="${esc(attachment.filename)}"></iframe>${save}`;
    } else {
      body.innerHTML = `<p>该文件类型（${esc(mime || '未知')}）不支持在线预览，请保存后查看。</p>${save}`;
    }
    body.querySelector('[data-save-att]')?.addEventListener('click', async (event) => {
      const button = event.currentTarget;
      button.disabled = true;
      try {
        const name = await saveAttachment(attachment.id, attachment.filename);
        if (name) toast(`已保存：${name}`, 'success');
      } catch (err) {
        toast(err.message, 'error');
      } finally {
        button.disabled = false;
      }
    });
  } catch (err) {
    const body = document.querySelector('#modal-root .modal-body');
    if (body) body.innerHTML = `<p class="muted">${esc(err.message)}</p>`;
    toast(err.message, 'error');
  }
}
