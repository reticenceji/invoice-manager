/* 与 Rust 后端通信的轻量封装（Tauri IPC）。
 *
 * 约定：
 * - 所有数据接口都走 `api_request` 命令，入参与原来的 REST 接口一致
 *   （method + path，path 可以带查询串，body 是 JSON 对象），返回值也和原接口的 JSON 相同，
 *   所以各视图代码里的 `api.get('/api/projects')` 之类调用不需要改。
 * - 附件内容、导出文件等需要二进制或系统对话框的操作各有独立命令。
 * - 页面通过 tauri.conf.json 的 `app.withGlobalTauri` 获得 `window.__TAURI__`，不需要打包工具。
 * - 命令失败时，Tauri 用后端的 AppError 对象 `{ status, code, message }` reject，
 *   这里统一转成带 `.status` / `.code` 的 Error。 */

function tauri() {
  const core = globalThis.__TAURI__?.core;
  if (!core) {
    throw new Error('当前页面需要在「发票报销管家」桌面应用中打开');
  }
  return core;
}

function toError(err) {
  if (err && typeof err === 'object' && typeof err.message === 'string') {
    const error = new Error(err.message);
    error.status = err.status;
    error.code = err.code;
    return error;
  }
  return new Error(typeof err === 'string' ? err : '操作失败，请重试');
}

async function invokeJson(command, args) {
  try {
    return await tauri().invoke(command, args);
  } catch (err) {
    throw toError(err);
  }
}

/** 与原 REST 接口等价的请求，例如 `request('GET', '/api/projects?status=active')`。 */
async function request(method, pathname, body) {
  const data = await invokeJson('api_request', {
    req: { method, path: pathname, body: body === undefined ? null : body },
  });
  return data ?? null;
}

export const api = {
  get: (pathname) => request('GET', pathname),
  post: (pathname, body) => request('POST', pathname, body ?? {}),
  patch: (pathname, body) => request('PATCH', pathname, body ?? {}),
  put: (pathname, body) => request('PUT', pathname, body ?? {}),
  del: (pathname) => request('DELETE', pathname),
};

/** 常见扩展名对应的 MIME 类型。 */
const MIME_BY_EXTENSION = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  webp: 'image/webp',
  gif: 'image/gif',
  bmp: 'image/bmp',
  avif: 'image/avif',
  heic: 'image/heic',
  heif: 'image/heif',
  svg: 'image/svg+xml',
  pdf: 'application/pdf',
  txt: 'text/plain',
  csv: 'text/csv',
  ofd: 'application/ofd',
  doc: 'application/msword',
  dot: 'application/msword',
  xls: 'application/vnd.ms-excel',
  xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  ppt: 'application/vnd.ms-powerpoint',
  pptx: 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
  zip: 'application/zip',
};

/**
 * 附件的 MIME 类型。浏览器会给出 `file.type`；桌面应用的系统文件对话框在某些平台上
 * 给空串或一律给 application/octet-stream（实测 Linux 如此），这时按扩展名推断，
 * 否则图片和 PDF 会无法在线预览。
 */
function mimeTypeOf(file) {
  const extension = /\.([^./\\]+)$/.exec(file.name)?.[1]?.toLowerCase();
  const byExtension = MIME_BY_EXTENSION[extension];
  if (file.type && file.type !== 'application/octet-stream') return file.type;
  return byExtension || file.type || 'application/octet-stream';
}

/**
 * 上传附件：文件内容作为原始二进制发送，目标路径、文件名与类型放在请求头里。
 * 注意 MIME 要单独用 `X-Mime` 传：Tauri 的 IPC 对二进制请求体会把 `Content-Type`
 * 固定成 `application/octet-stream`，传入的同名头不生效。
 */
export async function uploadAttachment(pathname, file) {
  let bytes;
  try {
    bytes = new Uint8Array(await file.arrayBuffer());
  } catch {
    throw new Error('无法读取文件内容');
  }
  try {
    return await tauri().invoke('upload_attachment', bytes, {
      headers: {
        'X-Path': pathname,
        'X-Filename': encodeURIComponent(file.name),
        'X-Mime': encodeURIComponent(mimeTypeOf(file)),
      },
    });
  } catch (err) {
    throw toError(err);
  }
}

/** 读取附件内容用于预览；返回的 Blob 类型取附件元信息里的 MIME。 */
export async function fetchAttachmentBlob(id, mime = 'application/octet-stream') {
  let buffer;
  try {
    buffer = await tauri().invoke('attachment_data', { id });
  } catch (err) {
    throw toError(err);
  }
  return new Blob([buffer], { type: mime });
}

function baseName(filePath) {
  const normalized = String(filePath || '').replace(/\\/g, '/');
  return normalized.slice(normalized.lastIndexOf('/') + 1);
}

/** “另存为”类命令的统一处理：用户取消时返回 null，否则返回保存的文件名。 */
function savedName(result) {
  return result && result.path ? baseName(result.path) : null;
}

/** 用系统“另存为”对话框保存附件原文件；取消时返回 null。 */
export async function saveAttachment(id, filename) {
  return savedName(await invokeJson('save_attachment', { id, filename }));
}

/** 按当前搜索条件导出报销清单 CSV；返回保存的文件名，取消时返回 null。 */
export async function exportCsv(searchParams) {
  const query = searchParams?.toString() ?? '';
  return savedName(await invokeJson('export_csv', { query }));
}

/** 导出一个项目的报销分类汇总表（CSV）；返回保存的文件名，取消时返回 null。 */
export async function exportReimburseSummary(projectId) {
  return savedName(await invokeJson('export_reimburse_summary_csv', { projectId }));
}

/** 把一个项目的全部材料合并成一个 PDF 并另存；取消时返回 null。 */
export async function exportProjectPdf(projectId) {
  const result = await invokeJson('export_project_pdf', { projectId });
  if (!result || !result.path) return null;
  return {
    filename: baseName(result.path),
    pageCount: result.pageCount,
    skipped: result.skipped,
    skippedCount: result.skippedCount,
  };
}

/** 重启应用（修改数据目录后需要重启才生效）。 */
export function relaunchApp() {
  return invokeJson('relaunch', {});
}
