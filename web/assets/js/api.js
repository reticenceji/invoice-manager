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

/** 下载筛选结果 CSV；返回保存的文件名。 */
export async function exportCsv(searchParams) {
  const query = searchParams?.toString();
  const res = await fetch(`/api/export.csv${query ? `?${query}` : ''}`);
  if (!res.ok) throw await readError(res);
  const blob = await res.blob();
  const disposition = res.headers.get('content-disposition') || '';
  const match = /filename\*=UTF-8''([^;]+)/i.exec(disposition);
  const filename = match ? decodeURIComponent(match[1]) : '发票报销清单.csv';
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
  return filename;
}
