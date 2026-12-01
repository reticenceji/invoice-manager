/* 与本地服务通信的轻量封装。 */

async function readError(res) {
  let message = `请求失败（HTTP ${res.status}）`;
  try {
    const data = await res.json();
    if (data?.error?.message) message = data.error.message;
  } catch {
    /* 非 JSON 错误响应 */
  }
  const error = new Error(message);
  error.status = res.status;
  return error;
}

async function request(method, pathname, body) {
  const options = { method, headers: {} };
  if (body !== undefined) {
    options.headers['Content-Type'] = 'application/json';
    options.body = JSON.stringify(body);
  }
  let res;
  try {
    res = await fetch(pathname, options);
  } catch {
    throw new Error('无法连接本地服务，请确认启动窗口仍在运行');
  }
  if (!res.ok) throw await readError(res);
  if (res.status === 204) return null;
  const contentType = res.headers.get('content-type') || '';
  if (!contentType.includes('application/json')) return null;
  return res.json();
}

export const api = {
  get: (pathname) => request('GET', pathname),
  post: (pathname, body) => request('POST', pathname, body ?? {}),
  patch: (pathname, body) => request('PATCH', pathname, body ?? {}),
  put: (pathname, body) => request('PUT', pathname, body ?? {}),
  del: (pathname) => request('DELETE', pathname),
};

export async function uploadAttachment(pathname, file) {
  let res;
  try {
    res = await fetch(pathname, {
      method: 'POST',
      headers: {
        'Content-Type': file.type || 'application/octet-stream',
        'X-Filename': encodeURIComponent(file.name),
      },
      body: file,
    });
  } catch {
    throw new Error('上传失败：无法连接本地服务');
  }
  if (!res.ok) throw await readError(res);
  return res.json();
}

export async function fetchAttachmentBlob(id) {
  const res = await fetch(`/api/attachments/${encodeURIComponent(id)}`);
  if (!res.ok) throw await readError(res);
  return res.blob();
}

export function attachmentDownloadUrl(id) {
  return `/api/attachments/${encodeURIComponent(id)}?download=1`;
}

/** 从 Content-Disposition 中取出服务端建议的文件名。 */
export function filenameFromDisposition(disposition, fallback) {
  const match = /filename\*=UTF-8''([^;]+)/i.exec(disposition || '');
  if (!match) return fallback;
  try {
    return decodeURIComponent(match[1]);
  } catch {
    return fallback;
  }
}

export function downloadBlob(blob, filename) {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

/** 下载筛选结果 CSV；返回保存的文件名。 */
export async function exportCsv(searchParams) {
  const query = searchParams?.toString();
  const res = await fetch(`/api/export.csv${query ? `?${query}` : ''}`);
  if (!res.ok) throw await readError(res);
  const blob = await res.blob();
  const filename = filenameFromDisposition(
    res.headers.get('content-disposition'),
    '发票报销清单.csv',
  );
  downloadBlob(blob, filename);
  return filename;
}

/** 下载一个项目的报销分类汇总表（CSV）；返回保存的文件名。 */
export async function exportReimburseSummary(projectId) {
  let res;
  try {
    res = await fetch(`/api/projects/${encodeURIComponent(projectId)}/reimburse-summary.csv`);
  } catch {
    throw new Error('无法连接本地服务，请确认启动窗口仍在运行');
  }
  if (!res.ok) throw await readError(res);
  const blob = await res.blob();
  const filename = filenameFromDisposition(
    res.headers.get('content-disposition'),
    '报销汇总.csv',
  );
  downloadBlob(blob, filename);
  return filename;
}

/** 把一个项目的全部材料合并成一个 PDF 并下载。 */
export async function exportProjectPdf(projectId) {
  let res;
  try {
    res = await fetch(`/api/projects/${encodeURIComponent(projectId)}/export.pdf`);
  } catch {
    throw new Error('无法连接本地服务，请确认启动窗口仍在运行');
  }
  if (!res.ok) throw await readError(res);

  let skipped = [];
  try {
    const raw = decodeURIComponent(res.headers.get('x-export-skipped-names') || '[]');
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) skipped = parsed.map(String);
  } catch {
    skipped = [];
  }

  const blob = await res.blob();
  const filename = filenameFromDisposition(res.headers.get('content-disposition'), '报销材料.pdf');
  const pageCount = Number(res.headers.get('x-export-pages') || 0) || 0;
  const skippedCount = Number(res.headers.get('x-export-skipped-count') || skipped.length) || 0;
  downloadBlob(blob, filename);
  return { filename, pageCount, skipped, skippedCount };
}
