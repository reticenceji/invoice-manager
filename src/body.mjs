import { AppError } from './errors.mjs';

export function sendJson(res, status, payload) {
  const body = JSON.stringify(payload);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
  });
  res.end(body);
}

export function sendText(res, status, text, headers = {}) {
  res.writeHead(status, {
    'Content-Type': 'text/plain; charset=utf-8',
    'Content-Length': Buffer.byteLength(text),
    'Cache-Control': 'no-store',
    ...headers,
  });
  res.end(text);
}

export function sendError(res, err) {
  if (res.headersSent) {
    res.destroy();
    return;
  }
  const status = err instanceof AppError ? err.status : 500;
  const code = err instanceof AppError ? err.code : 'internal_error';
  if (status >= 500) console.error('[服务端错误]', err);
  sendJson(res, status, {
    error: {
      code,
      message: status >= 500 ? '服务器内部错误，请查看启动窗口的日志' : err.message,
    },
  });
}

function collectBody(req, maxBytes) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    let tooLarge = false;
    req.on('data', (chunk) => {
      size += chunk.length;
      if (size > maxBytes) {
        tooLarge = true;
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => {
      if (tooLarge) {
        reject(new AppError(`请求内容超过限制（${Math.round(maxBytes / 1024 / 1024)}MB）`, {
          status: 413,
          code: 'payload_too_large',
        }));
        return;
      }
      resolve(Buffer.concat(chunks));
    });
    req.on('error', reject);
  });
}

export async function readJsonBody(req, maxBytes = 2 * 1024 * 1024) {
  const buffer = await collectBody(req, maxBytes);
  if (buffer.length === 0) return {};
  try {
    const parsed = JSON.parse(buffer.toString('utf8'));
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw new Error('not an object');
    }
    return parsed;
  } catch {
    throw new AppError('请求内容不是合法的 JSON 对象', { status: 400, code: 'invalid_json' });
  }
}

export async function readRawBody(req, maxBytes) {
  const buffer = await collectBody(req, maxBytes);
  if (buffer.length === 0) {
    throw new AppError('附件内容为空', { status: 400, code: 'empty_attachment' });
  }
  return buffer;
}
