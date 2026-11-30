import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createApi } from './api.mjs';
import { sendError } from './body.mjs';
import { AppError, notFound } from './errors.mjs';

const LOCAL_HOSTNAMES = new Set(['127.0.0.1', 'localhost', '::1', '[::1]']);

const MIME_TYPES = {
  '.html': 'text/html',
  '.css': 'text/css',
  '.js': 'text/javascript',
  '.mjs': 'text/javascript',
  '.json': 'application/json',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.gif': 'image/gif',
  '.webp': 'image/webp',
  '.ico': 'image/x-icon',
  '.woff2': 'font/woff2',
  '.txt': 'text/plain',
};

function isTextMime(mime) {
  return mime.startsWith('text/') || mime === 'application/json';
}

function forbidden(message) {
  return new AppError(message, { status: 403, code: 'forbidden' });
}

/** 只允许本机访问，防止局域网/恶意网页通过 DNS 重绑定访问本地数据。 */
function assertLocalRequest(req) {
  const hostHeader = req.headers.host;
  if (!hostHeader) throw forbidden('缺少 Host 请求头');
  let hostname;
  try {
    hostname = new URL(`http://${hostHeader}`).hostname;
  } catch {
    throw forbidden('Host 请求头不合法');
  }
  if (!LOCAL_HOSTNAMES.has(hostname)) throw forbidden('仅允许从本机访问');

  if (req.method !== 'GET' && req.method !== 'HEAD') {
    const origin = req.headers.origin;
    if (origin) {
      if (origin === 'null') throw forbidden('拒绝来自不受信任来源的请求');
      let originHost;
      try {
        originHost = new URL(origin).hostname;
      } catch {
        throw forbidden('Origin 请求头不合法');
      }
      if (!LOCAL_HOSTNAMES.has(originHost)) throw forbidden('拒绝跨站请求');
    }
  }
}

async function serveStatic(req, res, url, webDir) {
  let pathname;
  try {
    pathname = decodeURIComponent(url.pathname);
  } catch {
    throw notFound('页面不存在');
  }
  if (pathname === '/') pathname = '/index.html';
  const target = path.normalize(path.join(webDir, pathname));
  const rootPrefix = webDir.endsWith(path.sep) ? webDir : `${webDir}${path.sep}`;
  if (target !== webDir && !target.startsWith(rootPrefix)) throw notFound('页面不存在');

  let stat;
  try {
    stat = await fs.promises.stat(target);
  } catch {
    throw notFound('页面不存在');
  }
  if (!stat.isFile()) throw notFound('页面不存在');

  const mime = MIME_TYPES[path.extname(target).toLowerCase()] || 'application/octet-stream';
  res.writeHead(200, {
    'Content-Type': isTextMime(mime) ? `${mime}; charset=utf-8` : mime,
    'Content-Length': stat.size,
    'Cache-Control': 'no-cache',
    'X-Content-Type-Options': 'nosniff',
  });
  if (req.method === 'HEAD') {
    res.end();
    return;
  }
  const stream = fs.createReadStream(target);
  stream.on('error', () => res.destroy());
  stream.pipe(res);
}

export function createHttpServer({ config, repo, version, pickDirectory }) {
  const api = createApi({ repo, config, version, pickDirectory });

  const server = http.createServer(async (req, res) => {
    try {
      assertLocalRequest(req);
      const url = new URL(req.url || '/', `http://${req.headers.host || '127.0.0.1'}`);
      if (url.pathname === '/api' || url.pathname.startsWith('/api/')) {
        await api.handle(req, res, url);
        return;
      }
      if (req.method !== 'GET' && req.method !== 'HEAD') {
        throw new AppError('不支持的请求方法', { status: 405, code: 'method_not_allowed' });
      }
      await serveStatic(req, res, url, config.webDir);
    } catch (err) {
      sendError(res, err);
    }
  });

  server.on('clientError', (err, socket) => {
    if (socket.writable) socket.end('HTTP/1.1 400 Bad Request\r\n\r\n');
  });

  return server;
}
