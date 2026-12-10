import crypto from 'node:crypto';
import fs from 'node:fs';
import {
  backupDatabase,
  DEFAULT_MEAL_RATE_CENTS,
  listBackups,
  sha256,
} from './db.mjs';
import { badRequest, conflict, notFound } from './errors.mjs';
import { localDateString, localMonthString } from './config.mjs';
import { amountToChineseWords } from './chinese-amount.mjs';
import {
  idOrNull,
  normalizeFilename,
  oneOf,
  optionalText,
  parseAmountToCents,
  parseBooleanFlag,
  parseDateValue,
  parseLimit,
  parseOffset,
  requiredText,
} from './validate.mjs';

const PROJECT_STATUSES = ['active', 'done', 'archived'];
const ITEM_STATUSES = ['pending', 'submitted', 'reimbursed'];
const EVIDENCE_FILTERS = ['all', 'missing', 'complete'];
const REIMBURSE_COUNT_MODES = ['count', 'days'];
const SORT_ORDERS = {
  date_desc: 'i.expense_date DESC, i.created_at DESC',
  date_asc: 'i.expense_date ASC, i.created_at ASC',
  amount_desc: 'i.amount_cents IS NULL, i.amount_cents DESC, i.expense_date DESC',
  amount_asc: 'i.amount_cents IS NULL, i.amount_cents ASC, i.expense_date DESC',
  newest: 'i.created_at DESC',
};

const PROJECT_AGGREGATES = `
  (SELECT COUNT(*) FROM items i WHERE i.project_id = p.id) AS item_count,
  (SELECT COALESCE(SUM(i.amount_cents), 0) FROM items i WHERE i.project_id = p.id) AS items_total_cents,
  (SELECT COUNT(*) FROM items i WHERE i.project_id = p.id AND i.amount_cents IS NULL) AS missing_amount_count,
  (SELECT COUNT(*) FROM item_requirements r JOIN items i ON i.id = r.item_id
     WHERE i.project_id = p.id AND r.required = 1) AS required_total,
  (SELECT COUNT(*) FROM item_requirements r JOIN items i ON i.id = r.item_id
     WHERE i.project_id = p.id AND r.required = 1
       AND (r.satisfied_manual = 1 OR EXISTS (
         SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
       ))) AS required_done,
  (SELECT COUNT(*) FROM item_requirements r JOIN items i ON i.id = r.item_id
     WHERE i.project_id = p.id AND r.required = 1 AND r.satisfied_manual = 0
       AND NOT EXISTS (
         SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
       )) AS missing_required,
  (SELECT COUNT(*) FROM items i WHERE i.project_id = p.id AND NOT EXISTS (
     SELECT 1 FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1 AND r.satisfied_manual = 0
       AND NOT EXISTS (
         SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
       )
  )) AS ready_items,
  (SELECT COUNT(*) FROM attachments a WHERE a.project_id = p.id) AS attachment_count
`;

const PROJECT_SELECT = `
  SELECT p.id, p.name, p.start_date, p.end_date, p.content, p.status, p.meal_days,
         p.created_at, p.updated_at,
  ${PROJECT_AGGREGATES}
  FROM projects p
`;

const ITEM_SELECT = `
  SELECT i.id, i.project_id, i.title, i.category_id, c.name AS category_name,
         i.expense_date, i.amount_cents, i.payee, i.note, i.invoice_no,
         i.reimburse_status, i.deadline, i.reimburse_category_id, rc.name AS reimburse_category_name,
         rc.count_mode AS reimburse_count_mode, i.nights, i.created_at, i.updated_at,
         (SELECT COUNT(*) FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1) AS req_required,
         (SELECT COUNT(*) FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1
            AND (r.satisfied_manual = 1 OR EXISTS (
              SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
            ))) AS req_done,
         (SELECT COUNT(*) FROM attachments a WHERE a.item_id = i.id) AS attachment_count
  FROM items i
  LEFT JOIN categories c ON c.id = i.category_id
  LEFT JOIN reimburse_categories rc ON rc.id = i.reimburse_category_id
`;

const REQUIREMENT_SELECT = `
  SELECT r.id, r.item_id, r.credential_type_id, ct.name AS credential_type_name,
         r.required, r.satisfied_manual, r.note, r.sort_order
  FROM item_requirements r
  JOIN credential_types ct ON ct.id = r.credential_type_id
`;

const ATTACHMENT_META = `
  SELECT id, project_id, item_id, credential_type_id, filename, mime, size_bytes, sha256, created_at
  FROM attachments
`;

function likeEscape(value) {
  return String(value).replace(/[\\%_]/g, (ch) => `\\${ch}`);
}

function splitTerms(value) {
  return String(value ?? '')
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 8);
}

function nowIso() {
  return new Date().toISOString();
}

/** 出差天数：含首尾；没有结束日期时按 1 天计。 */
function tripDays(startDate, endDate) {
  const start = Date.parse(`${startDate}T00:00:00Z`);
  const end = Date.parse(`${endDate}T00:00:00Z`);
  if (!Number.isFinite(start) || !Number.isFinite(end) || end < start) return 1;
  return Math.round((end - start) / 86400000) + 1;
}

/** 全局每天餐标（分）；缺省或数据异常时回退到默认 100 元。 */
function readMealRateCents(db) {
  const row = db.prepare("SELECT value FROM app_settings WHERE key = 'meal_rate_cents'").get();
  const cents = Number(row?.value);
  return Number.isSafeInteger(cents) && cents >= 0 ? cents : DEFAULT_MEAL_RATE_CENTS;
}

function mapProject(row, mealRateCents) {
  const trip = tripDays(row.start_date, row.end_date);
  const customMealDays = row.meal_days === null || row.meal_days === undefined ? null : Number(row.meal_days);
  // 未单独设置时，餐标报销天数默认跟随出差天数（含首尾）；显式设为 0 表示不计餐补。
  const mealDays = customMealDays ?? trip;
  const mealCents = mealDays * mealRateCents;
  const itemsTotalCents = row.items_total_cents ?? 0;
  return {
    id: row.id,
    name: row.name,
    startDate: row.start_date,
    endDate: row.end_date,
    content: row.content,
    status: row.status,
    createdAt: row.created_at,
    updatedAt: row.updated_at,
    itemCount: row.item_count ?? 0,
    itemsTotalCents,
    mealDaysCustom: customMealDays,
    mealDays,
    tripDays: trip,
    mealRateCents,
    mealCents,
    totalCents: itemsTotalCents + mealCents,
    missingAmountCount: row.missing_amount_count ?? 0,
    requiredTotal: row.required_total ?? 0,
    requiredDone: row.required_done ?? 0,
    missingRequired: row.missing_required ?? 0,
    readyItems: row.ready_items ?? 0,
    attachmentCount: row.attachment_count ?? 0,
  };
}

function mapItem(row) {
  return {
    id: row.id,
    projectId: row.project_id,
    projectName: row.project_name ?? null,
    title: row.title,
    categoryId: row.category_id,
    categoryName: row.category_name,
    expenseDate: row.expense_date,
    amountCents: row.amount_cents,
    payee: row.payee,
    note: row.note,
    invoiceNo: row.invoice_no,
    reimburseStatus: row.reimburse_status,
    deadline: row.deadline,
    reimburseCategoryId: row.reimburse_category_id,
    reimburseCategoryName: row.reimburse_category_name,
    reimburseCountMode: row.reimburse_count_mode,
    nights: row.nights,
    createdAt: row.created_at,
    updatedAt: row.updated_at,
    reqRequired: row.req_required ?? 0,
    reqDone: row.req_done ?? 0,
    attachmentCount: row.attachment_count ?? 0,
  };
}

function mapAttachment(row) {
  return {
    id: row.id,
    projectId: row.project_id,
    itemId: row.item_id,
    credentialTypeId: row.credential_type_id,
    filename: row.filename,
    mime: row.mime,
    sizeBytes: row.size_bytes,
    sha256: row.sha256,
    createdAt: row.created_at,
  };
}

/** 将同一项目下的条目、凭据要求、附件元信息组装成前端直接可用的结构。 */
function hydrateItems(itemRows, requirementRows, attachmentRows) {
  const reqsByItem = new Map();
  for (const row of requirementRows) {
    const list = reqsByItem.get(row.item_id) ?? [];
    list.push({
      id: row.id,
      itemId: row.item_id,
      credentialTypeId: row.credential_type_id,
      credentialName: row.credential_type_name,
      required: Boolean(row.required),
      satisfiedManual: Boolean(row.satisfied_manual),
      note: row.note,
      sortOrder: row.sort_order,
      attachments: [],
      satisfied: false,
    });
    reqsByItem.set(row.item_id, list);
  }

  const attsByItem = new Map();
  for (const row of attachmentRows) {
    if (!row.item_id) continue;
    const meta = mapAttachment(row);
    const list = attsByItem.get(row.item_id) ?? [];
    list.push(meta);
    attsByItem.set(row.item_id, list);
  }

  return itemRows.map((row) => {
    const item = mapItem(row);
    const requirements = reqsByItem.get(item.id) ?? [];
    const attachments = attsByItem.get(item.id) ?? [];
    const assigned = new Set();
    for (const req of requirements) {
      req.attachments = attachments.filter((att) => att.credentialTypeId === req.credentialTypeId);
      req.attachments.forEach((att) => assigned.add(att.id));
      req.satisfied = req.satisfiedManual || req.attachments.length > 0;
    }
    const otherAttachments = attachments.filter((att) => !assigned.has(att.id));
    return {
      ...item,
      requirements,
      otherAttachments,
      ready: requirements.filter((req) => req.required).every((req) => req.satisfied),
    };
  });
}

function templateRequirements(db, categoryId) {
  if (!categoryId) return [];
  return db
    .prepare(
      'SELECT credential_type_id, required FROM category_requirements WHERE category_id = ? ORDER BY sort_order, rowid',
    )
    .all(categoryId)
    .map((row) => ({ credential_type_id: row.credential_type_id, required: row.required }));
}

export function createRepo(db, { dbPath, backupDir, maxUploadBytes = 50 * 1024 * 1024 } = {}) {
  /* ------------------------------------------------------------------ */
  /* 项目                                                                */
  /* ------------------------------------------------------------------ */

  function listProjects({ status, q } = {}) {
    const where = [];
    const params = [];
    if (status) {
      if (!PROJECT_STATUSES.includes(status)) throw badRequest('项目状态不合法');
      where.push('p.status = ?');
      params.push(status);
    }
    for (const term of splitTerms(q)) {
      where.push("(p.name LIKE ? ESCAPE '\\' OR p.content LIKE ? ESCAPE '\\')");
      const like = `%${likeEscape(term)}%`;
      params.push(like, like);
    }
    const sql = `${PROJECT_SELECT}
      ${where.length ? `WHERE ${where.join(' AND ')}` : ''}
      ORDER BY CASE p.status WHEN 'active' THEN 0 WHEN 'done' THEN 1 ELSE 2 END,
               p.start_date DESC, p.created_at DESC`;
    const mealRateCents = readMealRateCents(db);
    return db.prepare(sql).all(...params).map((row) => mapProject(row, mealRateCents));
  }

  function getProject(id) {
    const row = db.prepare(`${PROJECT_SELECT} WHERE p.id = ?`).get(id);
    if (!row) return null;
    const project = mapProject(row, readMealRateCents(db));

    const itemRows = db
      .prepare(`${ITEM_SELECT} WHERE i.project_id = ? ORDER BY i.expense_date ASC, i.created_at ASC, i.rowid ASC`)
      .all(id);
    const requirementRows = db
      .prepare(
        `${REQUIREMENT_SELECT}
         WHERE r.item_id IN (SELECT id FROM items WHERE project_id = ?)
         ORDER BY r.sort_order ASC, ct.sort_order ASC`,
      )
      .all(id);
    const attachmentRows = db
      .prepare(`${ATTACHMENT_META} WHERE project_id = ? ORDER BY created_at ASC`)
      .all(id);

    const items = hydrateItems(itemRows, requirementRows, attachmentRows);
    return {
      ...project,
      items,
      attachments: attachmentRows.filter((row) => row.item_id === null).map(mapAttachment),
    };
  }

  function createProject(data = {}) {
    const name = requiredText(data.name, '项目名称', 100);
    const content = requiredText(data.content, '项目内容', 5000);
    const startDate = parseDateValue(data.start_date, '开始日期', { required: true });
    const endDate = parseDateValue(data.end_date, '结束日期');
    if (endDate && endDate < startDate) throw badRequest('结束日期不能早于开始日期');
    const status = oneOf(data.status, PROJECT_STATUSES, '项目状态', 'active');
    const mealDays = parseMealDays(data.meal_days);

    const id = crypto.randomUUID();
    const now = nowIso();
    db.prepare(
      `INSERT INTO projects (id, name, start_date, end_date, content, status, meal_days, created_at, updated_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    ).run(id, name, startDate, endDate, content, status, mealDays, now, now);
    return getProject(id);
  }

  function updateProject(id, data = {}) {
    const existing = db.prepare('SELECT * FROM projects WHERE id = ?').get(id);
    if (!existing) throw notFound('项目不存在');

    const fields = [];
    const params = [];

    if (data.name !== undefined) {
      fields.push('name = ?');
      params.push(requiredText(data.name, '项目名称', 100));
    }
    if (data.content !== undefined) {
      fields.push('content = ?');
      params.push(requiredText(data.content, '项目内容', 5000));
    }
    let startDate = existing.start_date;
    if (data.start_date !== undefined) {
      startDate = parseDateValue(data.start_date, '开始日期', { required: true });
      fields.push('start_date = ?');
      params.push(startDate);
    }
    let endDate = existing.end_date;
    if (data.end_date !== undefined) {
      endDate = parseDateValue(data.end_date, '结束日期');
      fields.push('end_date = ?');
      params.push(endDate);
    }
    if (endDate && startDate && endDate < startDate) throw badRequest('结束日期不能早于开始日期');
    if (data.status !== undefined) {
      fields.push('status = ?');
      params.push(oneOf(data.status, PROJECT_STATUSES, '项目状态'));
    }
    if (data.meal_days !== undefined) {
      fields.push('meal_days = ?');
      params.push(parseMealDays(data.meal_days));
    }

    if (fields.length === 0) return getProject(id);
    fields.push('updated_at = ?');
    params.push(nowIso(), id);
    db.prepare(`UPDATE projects SET ${fields.join(', ')} WHERE id = ?`).run(...params);
    return getProject(id);
  }

  function deleteProject(id) {
    const project = getProject(id);
    if (!project) throw notFound('项目不存在');
    db.prepare('DELETE FROM projects WHERE id = ?').run(id);
    return { deleted: true, attachmentCount: project.attachmentCount };
  }

  /* ------------------------------------------------------------------ */
  /* 条目                                                                */
  /* ------------------------------------------------------------------ */

  function getItemDetail(id) {
    const row = db.prepare('SELECT project_id FROM items WHERE id = ?').get(id);
    if (!row) return null;
    const project = getProject(row.project_id);
    return project?.items.find((item) => item.id === id) ?? null;
  }

  /* ------------------------------------------------------------------ */
  /* 报销分类                                                            */
  /* ------------------------------------------------------------------ */

  function findBuiltinReimburseId(id) {
    const row = db.prepare('SELECT id FROM reimburse_categories WHERE id = ?').get(id);
    return row?.id ?? null;
  }

  /** 按类别 + 标题/商户关键词猜测报销分类；找不到时返回 null（未分类）。 */
  function autoReimburseCategoryId(categoryId, text) {
    const haystack = String(text ?? '');
    if (/行李|托运/.test(haystack)) return findBuiltinReimburseId('rc_luggage');
    if (/退票|改签|保险/.test(haystack)) return findBuiltinReimburseId('rc_insurance');
    const categoryName = categoryId
      ? (db.prepare('SELECT name FROM categories WHERE id = ?').get(categoryId)?.name ?? '')
      : '';
    if (categoryName === '打车') return findBuiltinReimburseId('rc_city');
    if (categoryName === '住宿') return findBuiltinReimburseId('rc_hotel');
    if (categoryName === '火车/飞机') {
      return /飞机|航班|机票|航空/.test(haystack)
        ? findBuiltinReimburseId('rc_flight')
        : findBuiltinReimburseId('rc_train_boat');
    }
    return null;
  }

  /** 未传（undefined）时按类别+关键词自动归类；显式传 null/'' 表示清除分类。 */
  function resolveReimburseCategoryId(value, { categoryId = null, text = '' } = {}) {
    if (value === undefined) {
      return autoReimburseCategoryId(categoryId, text);
    }
    if (value === null || value === '') return null;
    const id = String(value);
    if (!db.prepare('SELECT id FROM reimburse_categories WHERE id = ?').get(id)) {
      throw badRequest('报销分类不存在');
    }
    return id;
  }

  /** 天数：可空；填写时必须是 1-999 的整数。 */
  function parseNights(value) {
    if (value === undefined || value === null || value === '') return null;
    const n = Number(value);
    if (!Number.isInteger(n) || n < 1 || n > 999) throw badRequest('天数应为 1-999 的整数');
    return n;
  }

  /** 餐标报销天数：可空（跟随出差天数）；填写时必须是 0-3650 的整数，0 表示不计餐补。 */
  function parseMealDays(value) {
    if (value === undefined || value === null || value === '') return null;
    const n = Number(value);
    if (!Number.isInteger(n) || n < 0 || n > 3650) throw badRequest('餐标报销天数应为 0-3650 的整数');
    return n;
  }

  function listReimburseCategories() {
    return db
      .prepare(
        `SELECT rc.id, rc.name, rc.count_mode, rc.sort_order, rc.builtin,
                (SELECT COUNT(*) FROM items i WHERE i.reimburse_category_id = rc.id) AS item_usage
         FROM reimburse_categories rc
         ORDER BY rc.sort_order ASC, rc.created_at ASC, rc.rowid ASC`,
      )
      .all()
      .map((row) => ({
        id: row.id,
        name: row.name,
        countMode: row.count_mode,
        sortOrder: row.sort_order,
        builtin: Boolean(row.builtin),
        usage: row.item_usage ?? 0,
      }));
  }

  function createReimburseCategory(data = {}) {
    const name = requiredText(data.name, '报销分类名称', 60);
    const duplicate = db.prepare('SELECT id FROM reimburse_categories WHERE name = ? COLLATE NOCASE').get(name);
    if (duplicate) throw conflict('报销分类已存在');
    const countMode = oneOf(data.count_mode, REIMBURSE_COUNT_MODES, '统计方式', 'count');
    const { next } = db
      .prepare('SELECT COALESCE(MAX(sort_order), 0) + 10 AS next FROM reimburse_categories')
      .get();
    const id = crypto.randomUUID();
    db.prepare(
      'INSERT INTO reimburse_categories (id, name, sort_order, builtin, count_mode, created_at) VALUES (?, ?, ?, 0, ?, ?)',
    ).run(id, name, next, countMode, nowIso());
    return getBootstrap().reimbursementCategories.find((entry) => entry.id === id);
  }

  function updateReimburseCategory(id, data = {}) {
    const existing = db.prepare('SELECT id FROM reimburse_categories WHERE id = ?').get(id);
    if (!existing) throw notFound('报销分类不存在');
    const fields = [];
    const params = [];
    if (data.name !== undefined) {
      const name = requiredText(data.name, '报销分类名称', 60);
      const duplicate = db
        .prepare('SELECT id FROM reimburse_categories WHERE name = ? COLLATE NOCASE AND id != ?')
        .get(name, id);
      if (duplicate) throw conflict('报销分类已存在');
      fields.push('name = ?');
      params.push(name);
    }
    if (data.count_mode !== undefined) {
      fields.push('count_mode = ?');
      params.push(oneOf(data.count_mode, REIMBURSE_COUNT_MODES, '统计方式'));
    }
    if (fields.length > 0) {
      params.push(id);
      db.prepare(`UPDATE reimburse_categories SET ${fields.join(', ')} WHERE id = ?`).run(...params);
    }
    return getBootstrap().reimbursementCategories.find((entry) => entry.id === id);
  }

  function deleteReimburseCategory(id) {
    const category = db.prepare('SELECT id, name FROM reimburse_categories WHERE id = ?').get(id);
    if (!category) throw notFound('报销分类不存在');
    const affectedItems = db
      .prepare('SELECT COUNT(*) AS n FROM items WHERE reimburse_category_id = ?')
      .get(id).n ?? 0;
    // items.reimburse_category_id 为 ON DELETE SET NULL，条目会变为“未分类”。
    db.prepare('DELETE FROM reimburse_categories WHERE id = ?').run(id);
    return { deleted: true, name: category.name, affectedItems };
  }

  /** 把项目内未设置报销分类的条目按类别+关键词自动归类。 */
  function autoClassifyProjectItems(projectId) {
    if (!db.prepare('SELECT id FROM projects WHERE id = ?').get(projectId)) {
      throw notFound('项目不存在');
    }
    const rows = db
      .prepare(
        'SELECT id, category_id, title, payee FROM items WHERE project_id = ? AND reimburse_category_id IS NULL',
      )
      .all(projectId);
    const update = db.prepare('UPDATE items SET reimburse_category_id = ?, updated_at = ? WHERE id = ?');
    let updated = 0;
    for (const row of rows) {
      const id = autoReimburseCategoryId(row.category_id, `${row.title} ${row.payee ?? ''}`);
      if (id) {
        update.run(id, nowIso(), row.id);
        updated += 1;
      }
    }
    return { updated, total: rows.length };
  }

  /** 项目报销汇总：每个分类的单据数量（或天数）与申报金额，并计入项目级餐饮补助。 */
  function reimburseSummary(projectId) {
    const project = db
      .prepare('SELECT id, name, start_date, end_date, meal_days FROM projects WHERE id = ?')
      .get(projectId);
    if (!project) throw notFound('项目不存在');

    const mealRateCents = readMealRateCents(db);
    const trip = tripDays(project.start_date, project.end_date);
    const customMealDays = project.meal_days === null || project.meal_days === undefined ? null : Number(project.meal_days);
    const mealDays = customMealDays ?? trip;
    const mealCents = mealDays * mealRateCents;

    const agg = db
      .prepare(
        `SELECT reimburse_category_id AS id, COUNT(*) AS item_count,
                COALESCE(SUM(amount_cents), 0) AS total_cents,
                COALESCE(SUM(COALESCE(nights, 1)), 0) AS nights
         FROM items WHERE project_id = ? AND reimburse_category_id IS NOT NULL
         GROUP BY reimburse_category_id`,
      )
      .all(projectId);
    const byId = new Map(agg.map((row) => [row.id, row]));

    const rows = listReimburseCategories().map((category, index) => {
      const stats = byId.get(category.id);
      return {
        label: String(index + 1),
        id: category.id,
        name: category.name,
        countMode: category.countMode,
        itemCount: stats?.item_count ?? 0,
        totalCents: stats?.total_cents ?? 0,
        nights: stats?.nights ?? 0,
      };
    });

    const unclassified = db
      .prepare(
        `SELECT COUNT(*) AS item_count, COALESCE(SUM(amount_cents), 0) AS total_cents
         FROM items WHERE project_id = ? AND reimburse_category_id IS NULL`,
      )
      .get(projectId);
    const unclassifiedRow = {
      itemCount: unclassified.item_count ?? 0,
      totalCents: unclassified.total_cents ?? 0,
    };

    // 条目金额合计（不含餐饮补助），用于和项目级餐补分开核对。
    const itemsTotalCents =
      rows.reduce((sum, row) => sum + row.totalCents, 0) + unclassifiedRow.totalCents;

    // 餐饮补助直接属于项目：天数 × 全局每天餐标，作为汇总表中的独立一行。
    if (mealDays > 0) {
      rows.push({
        label: String(rows.length + 1),
        id: 'meal_allowance',
        kind: 'meal',
        name: '餐饮补助',
        countMode: 'days',
        itemCount: 0,
        totalCents: mealCents,
        nights: mealDays,
        mealRateCents,
      });
    }

    const totalCents = itemsTotalCents + mealCents;
    // 项目总金额 = 条目金额合计 + 餐饮补助，用于一致性检查。
    const projectTotal = db
      .prepare('SELECT COALESCE(SUM(amount_cents), 0) AS v FROM items WHERE project_id = ?')
      .get(projectId);
    const projectTotalCents = (projectTotal.v ?? 0) + mealCents;

    return {
      projectName: project.name,
      rows,
      unclassified: unclassifiedRow,
      meal: {
        days: mealDays,
        tripDays: trip,
        customDays: customMealDays,
        rateCents: mealRateCents,
        cents: mealCents,
      },
      total: {
        itemCount: rows.reduce((sum, row) => sum + row.itemCount, 0) + unclassifiedRow.itemCount,
        itemsTotalCents,
        mealCents,
        totalCents,
        totalAmountWords: amountToChineseWords(totalCents),
        projectTotalCents,
        matchesProjectTotal: totalCents === projectTotalCents,
      },
    };
  }

  function resolveCredentialType(entry = {}) {    if (entry.credential_type_id) {
      const type = db
        .prepare('SELECT id, name FROM credential_types WHERE id = ?')
        .get(String(entry.credential_type_id));
      if (!type) throw badRequest('凭据类型不存在');
      return type.id;
    }
    const name = requiredText(entry.name, '凭据名称', 60);
    const existing = db.prepare('SELECT id FROM credential_types WHERE name = ? COLLATE NOCASE').get(name);
    if (existing) return existing.id;
    const id = crypto.randomUUID();
    const { next } = db
      .prepare('SELECT COALESCE(MAX(sort_order), 0) + 1 AS next FROM credential_types')
      .get();
    db.prepare(
      'INSERT INTO credential_types (id, name, builtin, sort_order, created_at) VALUES (?, ?, 0, ?, ?)',
    ).run(id, name, next, nowIso());
    return id;
  }

  /** 把前端传入的凭据要求规范化（按类型去重，必需优先）。 */
  function normalizeRequirements(entries) {
    const seen = new Map();
    for (const entry of entries) {
      const typeId = resolveCredentialType(entry);
      const required = parseBooleanFlag(entry.required, true);
      const current = seen.get(typeId);
      if (current) current.required = current.required || required;
      else seen.set(typeId, { credentialTypeId: typeId, required });
    }
    return [...seen.values()];
  }

  function createItem(projectId, data = {}) {
    if (!db.prepare('SELECT id FROM projects WHERE id = ?').get(projectId)) {
      throw notFound('项目不存在');
    }
    const title = requiredText(data.title, '条目名称', 200);
    const expenseDate = parseDateValue(data.expense_date, '发生日期', { required: true });
    const amountCents = parseAmountToCents(data.amount, '金额');
    const categoryId = idOrNull(data.category_id);
    if (categoryId) {
      if (!db.prepare('SELECT id FROM categories WHERE id = ?').get(categoryId)) {
        throw badRequest('类别不存在');
      }
    }
    const payee = optionalText(data.payee, '商户/收款方', 200);
    const note = optionalText(data.note, '备注', 2000);
    const invoiceNo = optionalText(data.invoice_no, '发票号', 100);
    const reimburseStatus = oneOf(data.reimburse_status, ITEM_STATUSES, '报销状态', 'pending');
    const deadline = parseDateValue(data.deadline, '报销截止日期');
    const reimburseCategoryId = resolveReimburseCategoryId(data.reimburse_category_id, {
      categoryId,
      text: `${title} ${payee ?? ''}`,
    });
    const nights = parseNights(data.nights);

    const rawRequirements = Array.isArray(data.requirements)
      ? data.requirements
      : templateRequirements(db, categoryId);
    const requirements = normalizeRequirements(rawRequirements);

    const id = crypto.randomUUID();
    const now = nowIso();

    db.exec('BEGIN IMMEDIATE');
    try {
      db.prepare(
        `INSERT INTO items (id, project_id, title, category_id, expense_date, amount_cents, payee, note,
                            invoice_no, reimburse_status, deadline, reimburse_category_id, nights, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      ).run(
        id,
        projectId,
        title,
        categoryId,
        expenseDate,
        amountCents,
        payee,
        note,
        invoiceNo,
        reimburseStatus,
        deadline,
        reimburseCategoryId,
        nights,
        now,
        now,
      );
      const insertRequirement = db.prepare(
        `INSERT INTO item_requirements (id, item_id, credential_type_id, required, satisfied_manual, note, sort_order)
         VALUES (?, ?, ?, ?, 0, '', ?)`,
      );
      requirements.forEach((req, index) => {
        insertRequirement.run(crypto.randomUUID(), id, req.credentialTypeId, req.required ? 1 : 0, index);
      });
      db.exec('COMMIT');
    } catch (err) {
      db.exec('ROLLBACK');
      throw err;
    }
    return getItemDetail(id);
  }

  function updateItem(id, data = {}) {
    const existing = db.prepare('SELECT * FROM items WHERE id = ?').get(id);
    if (!existing) throw notFound('条目不存在');

    const fields = [];
    const params = [];
    if (data.title !== undefined) {
      fields.push('title = ?');
      params.push(requiredText(data.title, '条目名称', 200));
    }
    if (data.category_id !== undefined) {
      const categoryId = idOrNull(data.category_id);
      if (categoryId && !db.prepare('SELECT id FROM categories WHERE id = ?').get(categoryId)) {
        throw badRequest('类别不存在');
      }
      fields.push('category_id = ?');
      params.push(categoryId);
    }
    if (data.expense_date !== undefined) {
      fields.push('expense_date = ?');
      params.push(parseDateValue(data.expense_date, '发生日期', { required: true }));
    }
    if (data.amount !== undefined) {
      fields.push('amount_cents = ?');
      params.push(parseAmountToCents(data.amount, '金额'));
    }
    if (data.payee !== undefined) {
      fields.push('payee = ?');
      params.push(optionalText(data.payee, '商户/收款方', 200));
    }
    if (data.note !== undefined) {
      fields.push('note = ?');
      params.push(optionalText(data.note, '备注', 2000));
    }
    if (data.invoice_no !== undefined) {
      fields.push('invoice_no = ?');
      params.push(optionalText(data.invoice_no, '发票号', 100));
    }
    if (data.reimburse_status !== undefined) {
      fields.push('reimburse_status = ?');
      params.push(oneOf(data.reimburse_status, ITEM_STATUSES, '报销状态'));
    }
    if (data.deadline !== undefined) {
      fields.push('deadline = ?');
      params.push(parseDateValue(data.deadline, '报销截止日期'));
    }
    if (data.reimburse_category_id !== undefined) {
      fields.push('reimburse_category_id = ?');
      params.push(
        resolveReimburseCategoryId(data.reimburse_category_id, {
          categoryId: existing.category_id,
          text: `${existing.title} ${existing.payee ?? ''}`,
        }),
      );
    }
    if (data.nights !== undefined) {
      fields.push('nights = ?');
      params.push(parseNights(data.nights));
    }

    if (fields.length > 0) {
      fields.push('updated_at = ?');
      params.push(nowIso(), id);
      db.prepare(`UPDATE items SET ${fields.join(', ')} WHERE id = ?`).run(...params);
    }
    return getItemDetail(id);
  }

  function deleteItem(id) {
    const existing = db.prepare('SELECT project_id FROM items WHERE id = ?').get(id);
    if (!existing) throw notFound('条目不存在');
    db.prepare('DELETE FROM items WHERE id = ?').run(id);
    return { deleted: true, projectId: existing.project_id };
  }

  /** 项目内批量流转报销状态：全部提交只推进待报销；全部报销推进待报销/已提交。 */
  function bulkUpdateItemStatus(projectId, status) {
    if (!db.prepare('SELECT id FROM projects WHERE id = ?').get(projectId)) {
      throw notFound('项目不存在');
    }
    const target = oneOf(status, ['submitted', 'reimbursed'], '报销状态');
    const now = nowIso();
    const result =
      target === 'submitted'
        ? db
            .prepare(
              "UPDATE items SET reimburse_status = 'submitted', updated_at = ? WHERE project_id = ? AND reimburse_status = 'pending'",
            )
            .run(now, projectId)
        : db
            .prepare(
              "UPDATE items SET reimburse_status = 'reimbursed', updated_at = ? WHERE project_id = ? AND reimburse_status != 'reimbursed'",
            )
            .run(now, projectId);
    return { status: target, updated: Number(result.changes ?? 0) };
  }

  /* ------------------------------------------------------------------ */
  /* 凭据要求                                                            */
  /* ------------------------------------------------------------------ */

  function addRequirement(itemId, data = {}) {
    if (!db.prepare('SELECT id FROM items WHERE id = ?').get(itemId)) throw notFound('条目不存在');
    const typeId = resolveCredentialType(data);
    const exists = db
      .prepare('SELECT id FROM item_requirements WHERE item_id = ? AND credential_type_id = ?')
      .get(itemId, typeId);
    if (exists) throw conflict('该凭据要求已存在');
    const required = parseBooleanFlag(data.required, true);
    const note = optionalText(data.note, '凭据备注', 500);
    const { next } = db
      .prepare('SELECT COALESCE(MAX(sort_order), 0) + 1 AS next FROM item_requirements WHERE item_id = ?')
      .get(itemId);
    const id = crypto.randomUUID();
    db.prepare(
      `INSERT INTO item_requirements (id, item_id, credential_type_id, required, satisfied_manual, note, sort_order)
       VALUES (?, ?, ?, ?, 0, ?, ?)`,
    ).run(id, itemId, typeId, required ? 1 : 0, note, next);
    return { requirement: { id }, item: getItemDetail(itemId) };
  }

  function updateRequirement(id, data = {}) {
    const existing = db.prepare('SELECT * FROM item_requirements WHERE id = ?').get(id);
    if (!existing) throw notFound('凭据要求不存在');
    const fields = [];
    const params = [];
    if (data.required !== undefined) {
      fields.push('required = ?');
      params.push(parseBooleanFlag(data.required, true) ? 1 : 0);
    }
    if (data.satisfied_manual !== undefined) {
      fields.push('satisfied_manual = ?');
      params.push(parseBooleanFlag(data.satisfied_manual, false) ? 1 : 0);
    }
    if (data.note !== undefined) {
      fields.push('note = ?');
      params.push(optionalText(data.note, '凭据备注', 500));
    }
    if (fields.length > 0) {
      params.push(id);
      db.prepare(`UPDATE item_requirements SET ${fields.join(', ')} WHERE id = ?`).run(...params);
    }
    return { item: getItemDetail(existing.item_id) };
  }

  function deleteRequirement(id) {
    const existing = db.prepare('SELECT item_id FROM item_requirements WHERE id = ?').get(id);
    if (!existing) throw notFound('凭据要求不存在');
    db.prepare('DELETE FROM item_requirements WHERE id = ?').run(id);
    return { deleted: true, item: getItemDetail(existing.item_id) };
  }

  /* ------------------------------------------------------------------ */
  /* 附件                                                                */
  /* ------------------------------------------------------------------ */

  function addAttachment({
    projectId = null,
    itemId = null,
    credentialTypeId = null,
    filename,
    mime,
    data,
  } = {}) {
    if (!Buffer.isBuffer(data) || data.length === 0) throw badRequest('附件内容为空');
    if (data.length > maxUploadBytes) {
      throw badRequest(`附件超过大小限制（${Math.round(maxUploadBytes / 1024 / 1024)}MB）`);
    }
    let project;
    if (itemId) {
      const item = db.prepare('SELECT id, project_id FROM items WHERE id = ?').get(itemId);
      if (!item) throw notFound('条目不存在');
      project = item.project_id;
      if (credentialTypeId && !db.prepare('SELECT id FROM credential_types WHERE id = ?').get(credentialTypeId)) {
        throw badRequest('凭据类型不存在');
      }
    } else {
      if (!projectId) throw badRequest('缺少项目或条目参数');
      if (!db.prepare('SELECT id FROM projects WHERE id = ?').get(projectId)) throw notFound('项目不存在');
      project = projectId;
      credentialTypeId = null;
    }

    const safeName = normalizeFilename(filename, '附件');
    const safeMime = String(mime || 'application/octet-stream')
      .split(';')[0]
      .trim()
      .slice(0, 120) || 'application/octet-stream';
    const id = crypto.randomUUID();
    const createdAt = nowIso();
    db.prepare(
      `INSERT INTO attachments (id, project_id, item_id, credential_type_id, filename, mime, size_bytes, sha256, data, created_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    ).run(id, project, itemId, credentialTypeId, safeName, safeMime, data.length, sha256(data), data, createdAt);

    const row = db.prepare(`${ATTACHMENT_META} WHERE id = ?`).get(id);
    return mapAttachment(row);
  }

  function getAttachment(id) {
    return db.prepare('SELECT * FROM attachments WHERE id = ?').get(id) ?? null;
  }

  function deleteAttachment(id) {
    const row = db.prepare('SELECT item_id, project_id FROM attachments WHERE id = ?').get(id);
    if (!row) throw notFound('附件不存在');
    db.prepare('DELETE FROM attachments WHERE id = ?').run(id);
    return { deleted: true, itemId: row.item_id, projectId: row.project_id };
  }

  /**
   * 按“项目附件 → 条目（按发生日期）→ 凭据要求顺序 → 其他附件”的顺序，
   * 取出项目全部附件及文件内容，供导出 PDF 使用。
   */
  function listProjectMaterials(projectId) {
    const project = db
      .prepare('SELECT id, name, start_date, end_date, status FROM projects WHERE id = ?')
      .get(projectId);
    if (!project) throw notFound('项目不存在');

    const rows = db
      .prepare(
        `SELECT a.id, a.item_id, a.credential_type_id, a.filename, a.mime, a.size_bytes, a.data, a.created_at,
                i.title AS item_title, i.expense_date,
                ct.name AS credential_name
         FROM attachments a
         LEFT JOIN items i ON i.id = a.item_id
         LEFT JOIN item_requirements r
           ON r.item_id = a.item_id AND r.credential_type_id = a.credential_type_id
         LEFT JOIN credential_types ct ON ct.id = a.credential_type_id
         WHERE a.project_id = ?
         ORDER BY CASE WHEN a.item_id IS NULL THEN 0 ELSE 1 END,
                  i.expense_date ASC, i.created_at ASC,
                  CASE WHEN a.item_id IS NULL THEN 0 WHEN r.id IS NULL THEN 1 ELSE 0 END,
                  r.sort_order ASC, a.created_at ASC, a.rowid ASC`,
      )
      .all(projectId);

    return {
      project: {
        id: project.id,
        name: project.name,
        startDate: project.start_date,
        endDate: project.end_date,
        status: project.status,
      },
      materials: rows.map((row) => ({
        id: row.id,
        itemId: row.item_id,
        itemTitle: row.item_title,
        expenseDate: row.expense_date,
        credentialName: row.credential_name,
        filename: row.filename,
        mime: row.mime,
        sizeBytes: row.size_bytes,
        createdAt: row.created_at,
        data: Buffer.from(row.data),
      })),
    };
  }

  /* ------------------------------------------------------------------ */
  /* 搜索                                                                */
  /* ------------------------------------------------------------------ */

  function buildSearchWhere(filters = {}) {
    const where = [];
    const params = [];

    for (const term of splitTerms(filters.q)) {
      const like = `%${likeEscape(term)}%`;
      where.push(`(
        i.title LIKE ? ESCAPE '\\' OR i.payee LIKE ? ESCAPE '\\' OR i.note LIKE ? ESCAPE '\\'
        OR i.invoice_no LIKE ? ESCAPE '\\' OR p.name LIKE ? ESCAPE '\\' OR p.content LIKE ? ESCAPE '\\'
        OR c.name LIKE ? ESCAPE '\\'
      )`);
      params.push(like, like, like, like, like, like, like);
    }
    if (filters.project_id) {
      where.push('i.project_id = ?');
      params.push(filters.project_id);
    }
    if (filters.category_id) {
      where.push('i.category_id = ?');
      params.push(filters.category_id);
    }
    if (filters.from) {
      where.push('i.expense_date >= ?');
      params.push(parseDateValue(filters.from, '开始日期'));
    }
    if (filters.to) {
      where.push('i.expense_date <= ?');
      params.push(parseDateValue(filters.to, '结束日期'));
    }
    if (filters.from && filters.to && filters.from > filters.to) {
      throw badRequest('日期区间不合法：开始日期晚于结束日期');
    }
    if (filters.reimburse_status && filters.reimburse_status !== 'all') {
      where.push('i.reimburse_status = ?');
      params.push(oneOf(filters.reimburse_status, ITEM_STATUSES, '报销状态'));
    }
    const evidence = filters.evidence && filters.evidence !== 'all' ? filters.evidence : 'all';
    if (!EVIDENCE_FILTERS.includes(evidence)) throw badRequest('凭据状态筛选不合法');
    if (evidence === 'missing') {
      where.push(missingRequirementExistsSql('i.id'));
    } else if (evidence === 'complete') {
      where.push(`NOT ${missingRequirementExistsSql('i.id')}`);
    }

    return { where, params };
  }

  function missingRequirementExistsSql(itemIdExpr) {
    return `EXISTS (
      SELECT 1 FROM item_requirements r WHERE r.item_id = ${itemIdExpr} AND r.required = 1 AND r.satisfied_manual = 0
        AND NOT EXISTS (
          SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
        )
    )`;
  }

  function search(filters = {}) {
    const { where, params } = buildSearchWhere(filters);
    const whereSql = where.length ? `WHERE ${where.join(' AND ')}` : '';
    const fromSql = `
      FROM items i
      JOIN projects p ON p.id = i.project_id
      LEFT JOIN categories c ON c.id = i.category_id
      ${whereSql}
    `;

    const sortKey = SORT_ORDERS[filters.sort] ? filters.sort : 'date_desc';
    const limit = parseLimit(filters.limit, { max: 500, fallback: 100 });
    const offset = parseOffset(filters.offset);

    const rows = db
      .prepare(
        `SELECT i.id, i.project_id, p.name AS project_name, p.start_date AS project_start_date,
                p.end_date AS project_end_date, i.title, i.category_id, c.name AS category_name,
                i.expense_date, i.amount_cents, i.payee, i.note, i.invoice_no, i.reimburse_status, i.deadline,
                i.created_at,
                (SELECT COUNT(*) FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1) AS req_required,
                (SELECT COUNT(*) FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1
                   AND (r.satisfied_manual = 1 OR EXISTS (
                     SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
                   ))) AS req_done,
                (SELECT group_concat(ct2.name, '、') FROM item_requirements r2
                   JOIN credential_types ct2 ON ct2.id = r2.credential_type_id
                   WHERE r2.item_id = i.id AND r2.required = 1 AND r2.satisfied_manual = 0
                     AND NOT EXISTS (
                       SELECT 1 FROM attachments a2 WHERE a2.item_id = r2.item_id AND a2.credential_type_id = r2.credential_type_id
                     )) AS missing_names
         ${fromSql}
         ORDER BY ${SORT_ORDERS[sortKey]}, i.rowid DESC
         LIMIT ? OFFSET ?`,
      )
      .all(...params, limit, offset);

    const summary = db
      .prepare(`SELECT COUNT(*) AS total, COALESCE(SUM(i.amount_cents), 0) AS total_cents ${fromSql}`)
      .get(...params);

    return {
      total: summary.total ?? 0,
      totalAmountCents: summary.total_cents ?? 0,
      limit,
      offset,
      rows: rows.map((row) => ({
        ...mapItem(row),
        projectStartDate: row.project_start_date,
        projectEndDate: row.project_end_date,
        missingNames: row.missing_names ? String(row.missing_names).split('、') : [],
      })),
    };
  }

  function exportRows(filters = {}) {
    return search({ ...filters, limit: 5000, offset: 0, sort: filters.sort || 'date_desc' }).rows;
  }

  /* ------------------------------------------------------------------ */
  /* 概览                                                                */
  /* ------------------------------------------------------------------ */

  function dashboard() {
    const today = localDateString();
    const month = localMonthString();
    const inSevenDays = localDateString(new Date(Date.now() + 7 * 86400000));

    const pending = db
      .prepare("SELECT COUNT(*) AS n, COALESCE(SUM(amount_cents), 0) AS v FROM items WHERE reimburse_status = 'pending'")
      .get();
    const activeProjects = db.prepare("SELECT COUNT(*) AS n FROM projects WHERE status = 'active'").get();
    const monthSpent = db
      .prepare('SELECT COALESCE(SUM(amount_cents), 0) AS v FROM items WHERE substr(expense_date, 1, 7) = ?')
      .get(month);
    const missingItems = db
      .prepare(`SELECT COUNT(*) AS n FROM items i WHERE ${missingRequirementExistsSql('i.id')}`)
      .get();

    const missingRows = db
      .prepare(
        `SELECT i.id AS item_id, i.title, i.expense_date, i.amount_cents, p.id AS project_id, p.name AS project_name,
                (SELECT group_concat(ct.name, '、') FROM item_requirements r
                   JOIN credential_types ct ON ct.id = r.credential_type_id
                   WHERE r.item_id = i.id AND r.required = 1 AND r.satisfied_manual = 0
                     AND NOT EXISTS (
                       SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
                     )) AS missing_names
         FROM items i JOIN projects p ON p.id = i.project_id
         WHERE ${missingRequirementExistsSql('i.id')}
         ORDER BY p.start_date DESC, i.expense_date ASC
         LIMIT 200`,
      )
      .all();

    const groups = new Map();
    for (const row of missingRows) {
      const group = groups.get(row.project_id) ?? {
        projectId: row.project_id,
        projectName: row.project_name,
        items: [],
      };
      group.items.push({
        itemId: row.item_id,
        title: row.title,
        expenseDate: row.expense_date,
        amountCents: row.amount_cents,
        missingNames: row.missing_names ? String(row.missing_names).split('、') : [],
      });
      groups.set(row.project_id, group);
    }

    const deadlineSelect = `
      SELECT i.id AS item_id, i.title, i.expense_date, i.amount_cents, i.deadline, i.reimburse_status,
             p.id AS project_id, p.name AS project_name
      FROM items i JOIN projects p ON p.id = i.project_id
    `;
    const overdue = db
      .prepare(
        `${deadlineSelect}
         WHERE i.reimburse_status != 'reimbursed' AND i.deadline IS NOT NULL AND i.deadline < ?
         ORDER BY i.deadline ASC LIMIT 50`,
      )
      .all(today)
      .map(mapDeadlineRow);
    const upcoming = db
      .prepare(
        `${deadlineSelect}
         WHERE i.reimburse_status != 'reimbursed' AND i.deadline IS NOT NULL
           AND i.deadline >= ? AND i.deadline <= ?
         ORDER BY i.deadline ASC LIMIT 50`,
      )
      .all(today, inSevenDays)
      .map(mapDeadlineRow);

    const recent = db
      .prepare(
        `SELECT i.id AS item_id, i.title, i.expense_date, i.amount_cents, i.deadline, i.reimburse_status,
                p.id AS project_id, p.name AS project_name
         FROM items i JOIN projects p ON p.id = i.project_id
         ORDER BY i.created_at DESC LIMIT 8`,
      )
      .all()
      .map(mapDeadlineRow);

    return {
      summary: {
        pendingCount: pending.n ?? 0,
        pendingAmountCents: pending.v ?? 0,
        activeProjects: activeProjects.n ?? 0,
        missingItems: missingItems.n ?? 0,
        monthSpentCents: monthSpent.v ?? 0,
        month,
      },
      missingGroups: [...groups.values()],
      overdue,
      upcoming,
      recent,
    };
  }

  function mapDeadlineRow(row) {
    return {
      itemId: row.item_id,
      projectId: row.project_id,
      projectName: row.project_name,
      title: row.title,
      expenseDate: row.expense_date,
      amountCents: row.amount_cents,
      deadline: row.deadline,
      reimburseStatus: row.reimburse_status,
    };
  }

  /* ------------------------------------------------------------------ */
  /* 设置 / 基础数据                                                     */
  /* ------------------------------------------------------------------ */

  function getMealSettings() {
    return { mealRateCents: readMealRateCents(db) };
  }

  /** 全局每天餐标（元）；0 表示不计餐补。 */
  function updateMealRate(value) {
    const cents = parseAmountToCents(value, '每日餐标');
    if (cents === null) throw badRequest('每日餐标不能为空');
    db.prepare(
      `INSERT INTO app_settings (key, value) VALUES ('meal_rate_cents', ?)
       ON CONFLICT(key) DO UPDATE SET value = excluded.value`,
    ).run(String(cents));
    return getMealSettings();
  }

  function getBootstrap() {
    const credentialTypes = db
      .prepare(
        `SELECT ct.id, ct.name, ct.builtin, ct.sort_order,
                (SELECT COUNT(*) FROM item_requirements r WHERE r.credential_type_id = ct.id) AS req_usage,
                (SELECT COUNT(*) FROM category_requirements cr WHERE cr.credential_type_id = ct.id) AS template_usage,
                (SELECT COUNT(*) FROM attachments a WHERE a.credential_type_id = ct.id) AS attachment_usage
         FROM credential_types ct ORDER BY ct.sort_order ASC, ct.name ASC`,
      )
      .all()
      .map((row) => ({
        id: row.id,
        name: row.name,
        builtin: Boolean(row.builtin),
        sortOrder: row.sort_order,
        usage: (row.req_usage ?? 0) + (row.template_usage ?? 0),
        requirementUsage: row.req_usage ?? 0,
        templateUsage: row.template_usage ?? 0,
        attachmentUsage: row.attachment_usage ?? 0,
      }));

    const categories = db
      .prepare(
        `SELECT c.id, c.name, c.sort_order, c.builtin,
                (SELECT COUNT(*) FROM items i WHERE i.category_id = c.id) AS item_count
         FROM categories c ORDER BY c.sort_order ASC, c.name ASC`,
      )
      .all()
      .map((row) => ({
        id: row.id,
        name: row.name,
        sortOrder: row.sort_order,
        builtin: Boolean(row.builtin),
        itemCount: row.item_count ?? 0,
        requirements: [],
      }));
    const categoryById = new Map(categories.map((cat) => [cat.id, cat]));
    const templateRows = db
      .prepare(
        `SELECT cr.category_id, cr.credential_type_id, cr.required, ct.name AS credential_type_name
         FROM category_requirements cr JOIN credential_types ct ON ct.id = cr.credential_type_id
         ORDER BY cr.sort_order ASC, ct.sort_order ASC`,
      )
      .all();
    for (const row of templateRows) {
      categoryById.get(row.category_id)?.requirements.push({
        credentialTypeId: row.credential_type_id,
        credentialName: row.credential_type_name,
        required: Boolean(row.required),
      });
    }

    const attachmentBytes = db
      .prepare('SELECT COALESCE(SUM(size_bytes), 0) AS v FROM attachments')
      .get();

    return {
      credentialTypes,
      categories,
      reimbursementCategories: listReimburseCategories(),
      settings: getMealSettings(),
      dataFile: dbPath,
      dbSizeBytes: safeSize(dbPath),
      attachmentBytes: attachmentBytes.v ?? 0,
      backups: listBackups(backupDir),
      maxUploadMB: Math.round(maxUploadBytes / 1024 / 1024),
    };
  }

  function createCategory(data = {}) {
    const name = requiredText(data.name, '类别名称', 60);
    const duplicate = db.prepare('SELECT id FROM categories WHERE name = ? COLLATE NOCASE').get(name);
    if (duplicate) throw conflict('类别已存在');
    const { next } = db.prepare('SELECT COALESCE(MAX(sort_order), 0) + 10 AS next FROM categories').get();
    const id = crypto.randomUUID();
    db.prepare('INSERT INTO categories (id, name, sort_order, builtin) VALUES (?, ?, ?, 0)').run(id, name, next);
    return getBootstrap().categories.find((category) => category.id === id);
  }

  function deleteCategory(id) {
    const category = db.prepare('SELECT id, name FROM categories WHERE id = ?').get(id);
    if (!category) throw notFound('类别不存在');
    const affectedItems = db.prepare('SELECT COUNT(*) AS n FROM items WHERE category_id = ?').get(id).n ?? 0;
    const removedRequirements =
      db.prepare('SELECT COUNT(*) AS n FROM category_requirements WHERE category_id = ?').get(id).n ?? 0;
    // items.category_id 为 ON DELETE SET NULL，条目会变为“未分类”；类别模板随之级联删除。
    db.prepare('DELETE FROM categories WHERE id = ?').run(id);
    return {
      deleted: true,
      name: category.name,
      affectedItems,
      removedRequirements,
    };
  }

  function createCredentialType(data = {}) {    const name = requiredText(data.name, '凭据类型名称', 60);
    const duplicate = db.prepare('SELECT id FROM credential_types WHERE name = ? COLLATE NOCASE').get(name);
    if (duplicate) throw conflict('凭据类型已存在');
    const { next } = db
      .prepare('SELECT COALESCE(MAX(sort_order), 0) + 1 AS next FROM credential_types')
      .get();
    const id = crypto.randomUUID();
    db.prepare(
      'INSERT INTO credential_types (id, name, builtin, sort_order, created_at) VALUES (?, ?, 0, ?, ?)',
    ).run(id, name, next, nowIso());
    return getBootstrap().credentialTypes.find((type) => type.id === id);
  }

  function updateCredentialType(id, data = {}) {
    const existing = db.prepare('SELECT id FROM credential_types WHERE id = ?').get(id);
    if (!existing) throw notFound('凭据类型不存在');
    const name = requiredText(data.name, '凭据类型名称', 60);
    const duplicate = db
      .prepare('SELECT id FROM credential_types WHERE name = ? COLLATE NOCASE AND id != ?')
      .get(name, id);
    if (duplicate) throw conflict('凭据类型已存在');
    db.prepare('UPDATE credential_types SET name = ? WHERE id = ?').run(name, id);
    return getBootstrap().credentialTypes.find((type) => type.id === id);
  }

  function deleteCredentialType(id) {
    const existing = db.prepare('SELECT * FROM credential_types WHERE id = ?').get(id);
    if (!existing) throw notFound('凭据类型不存在');
    const reqUsage = db
      .prepare('SELECT COUNT(*) AS n FROM item_requirements WHERE credential_type_id = ?')
      .get(id).n;
    const templateUsage = db
      .prepare('SELECT COUNT(*) AS n FROM category_requirements WHERE credential_type_id = ?')
      .get(id).n;
    if (reqUsage > 0 || templateUsage > 0) {
      const parts = [];
      if (reqUsage > 0) parts.push(`${reqUsage} 个条目要求`);
      if (templateUsage > 0) parts.push(`${templateUsage} 个类别模板`);
      throw conflict(`该凭据类型已被 ${parts.join('、')} 使用，无法删除。请先解除引用。`);
    }
    db.prepare('DELETE FROM credential_types WHERE id = ?').run(id);
    return { deleted: true };
  }

  function setCategoryRequirements(categoryId, entries = []) {
    if (!db.prepare('SELECT id FROM categories WHERE id = ?').get(categoryId)) {
      throw notFound('类别不存在');
    }
    if (!Array.isArray(entries)) throw badRequest('凭据模板格式不正确');
    const seen = new Set();
    const normalized = [];
    for (const entry of entries) {
      const typeId = String(entry.credential_type_id ?? entry.credentialTypeId ?? '');
      if (!typeId) throw badRequest('凭据模板缺少类型');
      if (seen.has(typeId)) continue;
      seen.add(typeId);
      if (!db.prepare('SELECT id FROM credential_types WHERE id = ?').get(typeId)) {
        throw badRequest('凭据类型不存在');
      }
      normalized.push({ typeId, required: parseBooleanFlag(entry.required, true) });
    }
    db.exec('BEGIN IMMEDIATE');
    try {
      db.prepare('DELETE FROM category_requirements WHERE category_id = ?').run(categoryId);
      const insert = db.prepare(
        'INSERT INTO category_requirements (category_id, credential_type_id, required, sort_order) VALUES (?, ?, ?, ?)',
      );
      normalized.forEach((entry, index) => insert.run(categoryId, entry.typeId, entry.required ? 1 : 0, index));
      db.exec('COMMIT');
    } catch (err) {
      db.exec('ROLLBACK');
      throw err;
    }
    return getBootstrap().categories.find((category) => category.id === categoryId);
  }

  /* ------------------------------------------------------------------ */
  /* 备份                                                                */
  /* ------------------------------------------------------------------ */

  function backup(label = 'manual') {
    return backupDatabase(db, backupDir, { label });
  }

  function maybeAutoBackup() {
    const backups = listBackups(backupDir);
    if (backups.length > 0) {
      const newest = new Date(backups[0].mtime).getTime();
      if (Date.now() - newest < 24 * 3600 * 1000) return null;
    }
    return backup('auto');
  }

  return {
    db,
    listProjects,
    getProject,
    createProject,
    updateProject,
    deleteProject,
    createItem,
    updateItem,
    deleteItem,
    bulkUpdateItemStatus,
    getItemDetail,
    addRequirement,
    updateRequirement,
    deleteRequirement,
    addAttachment,
    getAttachment,
    deleteAttachment,
    listProjectMaterials,
    search,
    exportRows,
    dashboard,
    getBootstrap,
    getMealSettings,
    updateMealRate,
    createCredentialType,
    updateCredentialType,
    deleteCredentialType,
    createCategory,
    deleteCategory,
    setCategoryRequirements,
    createReimburseCategory,
    updateReimburseCategory,
    deleteReimburseCategory,
    listReimburseCategories,
    reimburseSummary,
    autoClassifyProjectItems,
    backup,
    maybeAutoBackup,
    listBackups: () => listBackups(backupDir),
  };
}

function safeSize(file) {
  try {
    return fs.statSync(file).size;
  } catch {
    return 0;
  }
}
