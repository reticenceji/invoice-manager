import { attachmentDownloadUrl, fetchAttachmentBlob } from './api.js';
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
    const blob = await fetchAttachmentBlob(attachment.id);
    objectUrl = URL.createObjectURL(blob);
    const body = document.querySelector('#modal-root .modal-body');
    if (!body) return;
    const mime = attachment.mime || '';
    const download = `<div class="preview-actions"><a class="btn sm" href="${attachmentDownloadUrl(attachment.id)}">下载原文件</a></div>`;
    if (mime.startsWith('image/') && !mime.includes('svg')) {
      body.innerHTML = `<div class="preview-wrap"><img class="preview-image" src="${objectUrl}" alt="${esc(
        attachment.filename,
      )}"></div>${download}`;
    } else if (mime === 'application/pdf') {
      body.innerHTML = `<iframe class="preview-pdf" src="${objectUrl}" title="${esc(attachment.filename)}"></iframe>${download}`;
    } else {
      body.innerHTML = `<p>该文件类型（${esc(mime || '未知')}）不支持在线预览，请下载后查看。</p>${download}`;
    }
  } catch (err) {
    const body = document.querySelector('#modal-root .modal-body');
    if (body) body.innerHTML = `<p class="muted">${esc(err.message)}</p>`;
    toast(err.message, 'error');
  }
}
