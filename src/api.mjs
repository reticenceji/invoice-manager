import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { readJsonBody, readRawBody, sendJson } from './body.mjs';
import { localDateString, readConfigFile, writeConfigFile } from './config.mjs';
import { buildCsv, buildReimburseSummaryCsv, csvFilename } from './csv.mjs';
import { pickDirectory as defaultPickDirectory } from './directory-picker.mjs';
import { buildProjectPdf } from './pdf-export.mjs';
import { AppError, badRequest, notFound } from './errors.mjs';

const INLINE_PREVIEW_TYPES = new Set([
  'image/png',
  'image/jpeg',
  'image/gif',
  'image/webp',
  'image/bmp',
  'image/avif',
  'application/pdf',
]);

function decodeParam(value) {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

function queryFilters(query) {
  return {
    q: query.get('q') ?? '',
    project_id: query.get('project_id') || undefined,
    category_id: query.get('category_id') || undefined,
    from: query.get('from') || undefined,
    to: query.get('to') || undefined,
    evidence: query.get('evidence') || 'all',
    reimburse_status: query.get('reimburse_status') || 'all',
    sort: query.get('sort') || 'date_desc',
    limit: query.get('limit') ?? undefined,
    offset: query.get('offset') ?? undefined,
  };
}

function headerFilename(headerValue) {
  if (!headerValue) return '附件';
  try {
    return decodeURIComponent(String(headerValue));
  } catch {
    return String(headerValue);
  }
}

function contentDisposition(filename, inline) {
  const asciiFallback = filename.replace(/[^\x20-\x7e]/g, '_').replace(/["\\]/g, '_') || 'attachment';
  return `${inline ? 'inline' : 'attachment'}; filename="${asciiFallback}"; filename*=UTF-8''${encodeURIComponent(filename)}`;
}

/** 导出文件名的公共部分：去掉 Windows 不允许的字符。 */
function pdfExportBaseName(projectName) {
  return (
    String(projectName || '项目')
      .replace(/[\\/:*?"<>|\u0000-\u001f]/g, '_')
      .replace(/\s+/g, ' ')
      .replace(/[. ]+$/, '')
      .trim()
      .slice(0, 80) || '项目'
  );
}

/** 导出 PDF 的文件名。 */
function pdfExportFilename(projectName) {
  return `${pdfExportBaseName(projectName)}-报销材料-${localDateString().replace(/-/g, '')}.pdf`;
}

function resolveFromHome(raw, homeDir) {
  return path.isAbsolute(raw) ? path.normalize(raw) : path.resolve(homeDir, raw);
}

/** 保存数据目录设置：校验目录可写，可选先复制当前数据库，再原子写入 config.json。 */
function saveDataDirSetting({ config, repo, body }) {
  const raw = String(body?.dataDir ?? '').trim();
  if (!raw) throw badRequest('数据目录不能为空');
  if (raw.length > 240) throw badRequest('数据目录太长，请控制在 240 个字符以内');
  if (/[\u0000-\u001f]/.test(raw)) throw badRequest('数据目录包含非法字符');

  const homeDir = config.homeDir || path.dirname(config.configFile);
  const resolved = resolveFromHome(raw, homeDir);
  if (resolved.length > 240) throw badRequest('解析后的数据目录路径太长');

  let existedAsFile = false;
  try {
    existedAsFile = fs.existsSync(resolved) && !fs.statSync(resolved).isDirectory();
  } catch {
    existedAsFile = false;
  }
  if (existedAsFile) throw badRequest('目标路径已存在且不是目录');

  try {
    fs.mkdirSync(resolved, { recursive: true });
    const probe = path.join(resolved, `.invoice-write-test-${process.pid}-${Date.now()}`);
    fs.writeFileSync(probe, 'ok');
    fs.rmSync(probe, { force: true });
  } catch (err) {
    throw badRequest(`目标目录不可写：${err.message}`);
  }

  const targetDb = path.join(resolved, 'invoice-manager.db');
  let targetHasDatabase = false;
  try {
    if (fs.existsSync(targetDb)) {
      if (!fs.statSync(targetDb).isFile()) throw badRequest('目标目录里的 invoice-manager.db 不是文件');
      targetHasDatabase = true;
    }
  } catch (err) {
    if (err instanceof AppError) throw err;
    throw badRequest(`检查目标目录失败：${err.message}`);
  }

  const sameAsCurrent = path.resolve(config.dataDir) === resolved;
  let copied = false;
  if (body?.copyCurrent && !targetHasDatabase && !sameAsCurrent) {
    try {
      repo.db.prepare('VACUUM INTO ?').run(targetDb);
      copied = true;
    } catch (err) {
      throw badRequest(`复制当前数据失败：${err.message}`);
    }
  }

  let saved;
  try {
    saved = writeConfigFile({ dataDir: raw }, config.configFile);
  } catch (err) {
    throw badRequest(`写入配置文件失败：${err.message}`);
  }

  return {
    ok: true,
    savedDataDir: raw,
    resolvedDataDir: resolved,
    currentDataDir: config.dataDir,
    targetHasDatabase,
    sameAsCurrent,
    copied,
    restartRequired: true,
    envDataDir: config.envDataDir || null,
    configFile: config.configFile,
    config: saved,
  };
}

export function createApi({ repo, config, version, pickDirectory = defaultPickDirectory }) {
  const routes = [];
  const route = (method, pattern, handler, status = 200) => {
    routes.push({ method, pattern, handler, status });
  };

  route('GET', /^\/api\/health$/, async () => ({
    ok: true,
    version,
    uptimeSeconds: Math.round(process.uptime()),
  }));

  route('GET', /^\/api\/bootstrap$/, async () => {
    const fileConfig = readConfigFile(config.configFile);
    const raw = typeof fileConfig.dataDir === 'string' ? fileConfig.dataDir : null;
    const homeDir = config.homeDir || path.dirname(config.configFile);
    return {
      ok: true,
      version,
      ...repo.getBootstrap(),
      dataDirConfigured: Boolean(config.dataDirConfigured),
      configFile: config.configFile,
      homeDir,
      envDataDir: config.envDataDir || null,
      configuredDataDir: raw,
      configuredResolvedDataDir: resolveFromHome(raw ?? 'data', homeDir),
      activeDataDir: config.dataDir,
    };
  });

  route('GET', /^\/api\/projects$/, async ({ query }) => ({
    projects: repo.listProjects({ status: query.get('status') || undefined, q: query.get('q') || undefined }),
  }));

  route('POST', /^\/api\/projects$/, async ({ req }) => {
    const body = await readJsonBody(req);
    return { project: repo.createProject(body) };
  }, 201);

  route('GET', /^\/api\/projects\/([^/]+)$/, async ({ params }) => {
    const project = repo.getProject(params[0]);
    if (!project) throw notFound('项目不存在');
    return { project };
  });

  route('GET', /^\/api\/projects\/([^/]+)\/export\.pdf$/, async ({ res, params }) => {
    const { project, materials } = repo.listProjectMaterials(params[0]);
    const { bytes, pageCount, skipped } = await buildProjectPdf({ project, materials });
    const headers = {
      'Content-Type': 'application/pdf',
      'Content-Length': bytes.length,
      'Content-Disposition': contentDisposition(pdfExportFilename(project.name), false),
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
      'X-Export-Pages': String(pageCount),
    };
    if (skipped.length > 0) {
      headers['X-Export-Skipped-Count'] = String(skipped.length);
      // 文件名可能含中文，用 URL 编码后放进响应头。
      headers['X-Export-Skipped-Names'] = encodeURIComponent(JSON.stringify(skipped.slice(0, 10)));
    }
    res.writeHead(200, headers);
    res.end(bytes);
    return undefined;
  });

  route('PATCH', /^\/api\/projects\/([^/]+)$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    return { project: repo.updateProject(params[0], body) };
  });

  route('DELETE', /^\/api\/projects\/([^/]+)$/, async ({ params }) => ({
    ok: true,
    ...repo.deleteProject(params[0]),
  }));

  route('POST', /^\/api\/projects\/([^/]+)\/items$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    return { item: repo.createItem(params[0], body) };
  }, 201);

  route('PATCH', /^\/api\/items\/([^/]+)$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    return { item: repo.updateItem(params[0], body) };
  });

  route('DELETE', /^\/api\/items\/([^/]+)$/, async ({ params }) => ({
    ok: true,
    ...repo.deleteItem(params[0]),
  }));

  route('POST', /^\/api\/projects\/([^/]+)\/bulk-status$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    return { ok: true, ...repo.bulkUpdateItemStatus(params[0], body.status) };
  });

  route('POST', /^\/api\/items\/([^/]+)\/requirements$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    const result = repo.addRequirement(params[0], body);
    return { ok: true, requirement: result.requirement, item: result.item };
  }, 201);

  route('PATCH', /^\/api\/requirements\/([^/]+)$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    return { ok: true, ...repo.updateRequirement(params[0], body) };
  });

  route('DELETE', /^\/api\/requirements\/([^/]+)$/, async ({ params }) => ({
    ok: true,
    ...repo.deleteRequirement(params[0]),
  }));

  route('POST', /^\/api\/projects\/([^/]+)\/attachments$/, async ({ req, params }) => {
    const maxBytes = Math.round(config.maxUploadMB * 1024 * 1024);
    const data = await readRawBody(req, maxBytes);
    const attachment = repo.addAttachment({
      projectId: params[0],
      filename: headerFilename(req.headers['x-filename']),
      mime: req.headers['content-type'],
      data,
    });
    return { ok: true, attachment };
  }, 201);

  route('POST', /^\/api\/items\/([^/]+)\/attachments$/, async ({ req, params, query }) => {
    const maxBytes = Math.round(config.maxUploadMB * 1024 * 1024);
    const data = await readRawBody(req, maxBytes);
    const attachment = repo.addAttachment({
      itemId: params[0],
      credentialTypeId: query.get('credential_type_id') || null,
      filename: headerFilename(req.headers['x-filename']),
      mime: req.headers['content-type'],
      data,
    });
    return { ok: true, attachment, item: repo.getItemDetail(params[0]) };
  }, 201);

  route('GET', /^\/api\/attachments\/([^/]+)$/, async ({ res, params, query }) => {
    const attachment = repo.getAttachment(params[0]);
    if (!attachment) throw notFound('附件不存在');
    const buffer = Buffer.from(attachment.data);
    const inline = query.get('download') !== '1' && INLINE_PREVIEW_TYPES.has(attachment.mime);
    res.writeHead(200, {
      'Content-Type': attachment.mime || 'application/octet-stream',
      'Content-Length': buffer.length,
      'Content-Disposition': contentDisposition(attachment.filename, inline),
      'Cache-Control': 'private, max-age=120',
      'X-Content-Type-Options': 'nosniff',
    });
    res.end(buffer);
    return undefined;
  });

  route('DELETE', /^\/api\/attachments\/([^/]+)$/, async ({ params }) => ({
    ok: true,
    ...repo.deleteAttachment(params[0]),
  }));

  route('GET', /^\/api\/search$/, async ({ query }) => repo.search(queryFilters(query)));

  route('GET', /^\/api\/dashboard$/, async () => repo.dashboard());

  route('GET', /^\/api\/export\.csv$/, async ({ res, query }) => {
    const filters = queryFilters(query);
    const rows = repo.exportRows(filters);
    const csv = buildCsv(rows);
    res.writeHead(200, {
      'Content-Type': 'text/csv; charset=utf-8',
      'Content-Length': Buffer.byteLength(csv),
      'Content-Disposition': `attachment; filename="invoices.csv"; filename*=UTF-8''${encodeURIComponent(csvFilename())}`,
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
    });
    res.end(csv);
    return undefined;
  });

  route('GET', /^\/api\/projects\/([^/]+)\/reimburse-summary$/, async ({ params }) => {
    const summary = repo.reimburseSummary(params[0]);
    return { ok: true, ...summary };
  });

  route('POST', /^\/api\/projects\/([^/]+)\/auto-classify$/, async ({ params }) => ({
    ok: true,
    ...repo.autoClassifyProjectItems(params[0]),
  }));

  route('GET', /^\/api\/projects\/([^/]+)\/reimburse-summary\.csv$/, async ({ res, params }) => {
    const summary = repo.reimburseSummary(params[0]);
    const csv = buildReimburseSummaryCsv(summary);
    const filename = `${pdfExportBaseName(summary.projectName)}-报销汇总-${localDateString().replace(/-/g, '')}.csv`;
    res.writeHead(200, {
      'Content-Type': 'text/csv; charset=utf-8',
      'Content-Length': Buffer.byteLength(csv),
      'Content-Disposition': `attachment; filename="${filename.replace(/[^\x20-\x7e]/g, '_')}"; filename*=UTF-8''${encodeURIComponent(filename)}`,
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
    });
    res.end(csv);
    return undefined;
  });

  route('POST', /^\/api\/reimburse-categories$/, async ({ req }) => {
    const body = await readJsonBody(req);
    return { ok: true, reimburseCategory: repo.createReimburseCategory(body) };
  }, 201);

  route('PATCH', /^\/api\/reimburse-categories\/([^/]+)$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    return { ok: true, reimburseCategory: repo.updateReimburseCategory(params[0], body) };
  });

  route('DELETE', /^\/api\/reimburse-categories\/([^/]+)$/, async ({ params }) => ({
    ok: true,
    ...repo.deleteReimburseCategory(params[0]),
  }));

  route('POST', /^\/api\/backup$/, async () => ({
    ok: true,
    backup: repo.backup('manual'),
    backups: repo.listBackups(),
  }));

  route('PUT', /^\/api\/settings\/data-dir$/, async ({ req }) => {
    const body = await readJsonBody(req);
    return saveDataDirSetting({ config, repo, body });
  });

  route('PUT', /^\/api\/settings\/meal$/, async ({ req }) => {
    const body = await readJsonBody(req);
    return { ok: true, settings: repo.updateMealRate(body.meal_rate) };
  });

  route('POST', /^\/api\/pick-directory$/, async ({ req }) => {
    const body = await readJsonBody(req);
    const homeDir = config.homeDir || path.dirname(config.configFile);

    const isDirectory = (candidate) => {
      try {
        return Boolean(candidate) && fs.statSync(candidate).isDirectory();
      } catch {
        return false;
      }
    };

    let initialDir = isDirectory(config.dataDir) ? config.dataDir : homeDir;
    const requested = typeof body.initialDir === 'string' ? body.initialDir.trim() : '';
    if (requested) {
      const resolved = resolveFromHome(requested, homeDir);
      if (isDirectory(resolved)) initialDir = resolved;
    }

    const selected = await pickDirectory({ initialDir, title: '发票报销管家：选择数据保存目录' });
    return { ok: true, path: selected ? path.resolve(selected) : null, canceled: !selected };
  });

  route('POST', /^\/api\/open-config-dir$/, async () => {
    if (process.platform !== 'win32') {
      throw badRequest(`当前系统不支持自动打开目录，请手动打开：${path.dirname(config.configFile)}`);
    }
    spawn('explorer.exe', [path.dirname(config.configFile)], { detached: true, stdio: 'ignore' }).unref();
    return { ok: true, path: config.configFile };
  });

  route('POST', /^\/api\/open-data-dir$/, async () => {
    if (process.platform !== 'win32') {
      throw badRequest(`当前系统不支持自动打开目录，请手动打开：${config.dataDir}`);
    }
    spawn('explorer.exe', [config.dataDir], { detached: true, stdio: 'ignore' }).unref();
    return { ok: true, path: config.dataDir };
  });

  route('POST', /^\/api\/credential-types$/, async ({ req }) => {
    const body = await readJsonBody(req);
    return { ok: true, credentialType: repo.createCredentialType(body) };
  }, 201);
  route('PATCH', /^\/api\/credential-types\/([^/]+)$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    return { ok: true, credentialType: repo.updateCredentialType(params[0], body) };
  });

  route('DELETE', /^\/api\/credential-types\/([^/]+)$/, async ({ params }) => ({
    ok: true,
    ...repo.deleteCredentialType(params[0]),
  }));

  route('POST', /^\/api\/categories$/, async ({ req }) => {
    const body = await readJsonBody(req);
    return { ok: true, category: repo.createCategory(body) };
  }, 201);

  route('DELETE', /^\/api\/categories\/([^/]+)$/, async ({ params }) => ({
    ok: true,
    ...repo.deleteCategory(params[0]),
  }));

  route('PUT', /^\/api\/categories\/([^/]+)\/requirements$/, async ({ req, params }) => {
    const body = await readJsonBody(req);
    const entries = Array.isArray(body.requirements) ? body.requirements : [];
    return { ok: true, category: repo.setCategoryRequirements(params[0], entries) };
  });

  return {
    async handle(req, res, url) {
      const pathname = url.pathname.replace(/\/+$/, '') || '/';
      for (const entry of routes) {
        if (entry.method !== req.method) continue;
        const match = entry.pattern.exec(pathname);
        if (!match) continue;
        const params = match.slice(1).map(decodeParam);
        const result = await entry.handler({ req, res, url, params, query: url.searchParams });
        if (result !== undefined && !res.headersSent) sendJson(res, entry.status, result);
        return;
      }
      // 路径存在但方法不对时给出 405，便于排查。
      const pathExists = routes.some((entry) => entry.pattern.test(pathname));
      if (pathExists) {
        throw new AppError('不支持的请求方法', { status: 405, code: 'method_not_allowed' });
      }
      throw notFound('接口不存在');
    },
  };
}
