import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { openDatabase } from '../src/db.mjs';
import { createRepo } from '../src/repo.mjs';
import { loadConfig } from '../src/config.mjs';
import { createHttpServer } from '../src/http.mjs';

export const PNG_BYTES = Buffer.concat([
  Buffer.from('89504e470d0a1a0a', 'hex'),
  Buffer.from('发票图片占位内容', 'utf8'),
]);

export const PDF_BYTES = Buffer.from('%PDF-1.4\n发票占位内容\n%%EOF\n', 'utf8');

export function makeTempDb({ maxUploadBytes = 50 * 1024 * 1024 } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'invoice-test-'));
  const dbPath = path.join(dir, 'invoice-manager.db');
  const db = openDatabase(dbPath);
  const repo = createRepo(db, {
    dbPath,
    backupDir: path.join(dir, 'backups'),
    maxUploadBytes,
  });
  return {
    dir,
    dbPath,
    db,
    repo,
    cleanup() {
      try {
        db.close();
      } catch {
        /* ignore */
      }
      fs.rmSync(dir, { recursive: true, force: true });
    },
  };
}

export async function startTestServer({ maxUploadMB = 50, pickDirectory } = {}) {
  const temp = makeTempDb({ maxUploadBytes: Math.round(maxUploadMB * 1024 * 1024) });
  const baseConfig = loadConfig();
  const config = {
    ...baseConfig,
    dataDir: temp.dir,
    dbPath: temp.dbPath,
    backupDir: path.join(temp.dir, 'backups'),
    webDir: path.resolve('web'),
    configFile: path.join(temp.dir, 'config.json'),
    homeDir: temp.dir,
    envDataDir: null,
    port: 0,
    openBrowser: false,
    autoBackup: false,
    maxUploadMB,
  };
  const server = createHttpServer({ config, repo: temp.repo, version: 'test', pickDirectory });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const base = `http://127.0.0.1:${server.address().port}`;
  return {
    ...temp,
    config,
    server,
    base,
    port: server.address().port,
    async close() {
      await new Promise((resolve) => server.close(resolve));
      temp.cleanup();
    },
  };
}

export async function postJson(base, pathname, body) {
  const res = await fetch(`${base}${pathname}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  return { status: res.status, data: await res.json() };
}

export async function patchJson(base, pathname, body) {
  const res = await fetch(`${base}${pathname}`, {
    method: 'PATCH',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  return { status: res.status, data: await res.json() };
}

export async function putJson(base, pathname, body) {
  const res = await fetch(`${base}${pathname}`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  return { status: res.status, data: await res.json() };
}

export async function uploadAttachment(base, pathname, { filename, mime, bytes }) {
  const res = await fetch(`${base}${pathname}`, {
    method: 'POST',
    headers: {
      'Content-Type': mime,
      'X-Filename': encodeURIComponent(filename),
    },
    body: bytes,
  });
  return { status: res.status, data: await res.json() };
}

/** 用于测试 Host/Origin 等 fetch 不允许自定义的请求头。 */
export function rawRequest({ port, method = 'GET', pathname = '/', headers = {}, body = null }) {
  return new Promise((resolve, reject) => {
    const req = http.request(
      { host: '127.0.0.1', port, method, path: pathname, headers },
      (res) => {
        const chunks = [];
        res.on('data', (chunk) => chunks.push(chunk));
        res.on('end', () => {
          resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks).toString('utf8') });
        });
      },
    );
    req.on('error', reject);
    if (body !== null) req.write(body);
    req.end();
  });
}

export function seedProject(repo, overrides = {}) {
  return repo.createProject({
    name: '杭州浙大出差',
    start_date: '2026-11-10',
    end_date: '2026-11-12',
    content: '参加浙江大学实验室合作会议，往返杭州。',
    ...overrides,
  });
}
