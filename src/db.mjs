import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { timestampForFile } from './config.mjs';

export const SCHEMA_VERSION = 3;

/** 全局设置默认值：每天餐标 100 元（餐饮补助按天计算）。 */
export const DEFAULT_MEAL_RATE_CENTS = 10000;

/** 全局设置表（键值对），目前用于存放每天餐标。 */
const APP_SETTINGS_TABLE_SQL = `
CREATE TABLE IF NOT EXISTS app_settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
`;

/** 报销分类表单独成段：v1→v2 迁移时只重放这一段，避免索引引用尚不存在的列。 */
const REIMBURSE_TABLE_SQL = `
CREATE TABLE IF NOT EXISTS reimburse_categories (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  sort_order INTEGER NOT NULL DEFAULT 0,
  builtin INTEGER NOT NULL DEFAULT 0,
  count_mode TEXT NOT NULL DEFAULT 'count' CHECK (count_mode IN ('count', 'days')),
  created_at TEXT NOT NULL
);
`;

const SCHEMA_SQL = `
CREATE TABLE IF NOT EXISTS projects (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  start_date TEXT NOT NULL,
  end_date TEXT,
  content TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'done', 'archived')),
  meal_days INTEGER,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS categories (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  sort_order INTEGER NOT NULL DEFAULT 0,
  builtin INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS credential_types (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  builtin INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS category_requirements (
  category_id TEXT NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
  credential_type_id TEXT NOT NULL REFERENCES credential_types(id) ON DELETE RESTRICT,
  required INTEGER NOT NULL DEFAULT 1,
  sort_order INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (category_id, credential_type_id)
);

CREATE TABLE IF NOT EXISTS items (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  category_id TEXT REFERENCES categories(id) ON DELETE SET NULL,
  expense_date TEXT NOT NULL,
  amount_cents INTEGER,
  payee TEXT NOT NULL DEFAULT '',
  note TEXT NOT NULL DEFAULT '',
  invoice_no TEXT NOT NULL DEFAULT '',
  reimburse_status TEXT NOT NULL DEFAULT 'pending' CHECK (reimburse_status IN ('pending', 'submitted', 'reimbursed')),
  deadline TEXT,
  reimburse_category_id TEXT REFERENCES reimburse_categories(id) ON DELETE SET NULL,
  nights INTEGER,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS item_requirements (
  id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  credential_type_id TEXT NOT NULL REFERENCES credential_types(id) ON DELETE RESTRICT,
  required INTEGER NOT NULL DEFAULT 1,
  satisfied_manual INTEGER NOT NULL DEFAULT 0,
  note TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  UNIQUE (item_id, credential_type_id)
);

${REIMBURSE_TABLE_SQL}
${APP_SETTINGS_TABLE_SQL}
CREATE TABLE IF NOT EXISTS attachments (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  item_id TEXT REFERENCES items(id) ON DELETE CASCADE,
  credential_type_id TEXT REFERENCES credential_types(id) ON DELETE SET NULL,
  filename TEXT NOT NULL,
  mime TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  sha256 TEXT NOT NULL,
  data BLOB NOT NULL,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_items_project ON items(project_id);
CREATE INDEX IF NOT EXISTS idx_items_date ON items(expense_date);
CREATE INDEX IF NOT EXISTS idx_items_category ON items(category_id);
CREATE INDEX IF NOT EXISTS idx_items_status ON items(reimburse_status);
CREATE INDEX IF NOT EXISTS idx_req_item ON item_requirements(item_id);
CREATE INDEX IF NOT EXISTS idx_req_type ON item_requirements(credential_type_id);
CREATE INDEX IF NOT EXISTS idx_att_item ON attachments(item_id);
CREATE INDEX IF NOT EXISTS idx_att_project ON attachments(project_id);
CREATE INDEX IF NOT EXISTS idx_att_type ON attachments(credential_type_id);
CREATE INDEX IF NOT EXISTS idx_items_reimburse_cat ON items(reimburse_category_id);
`;

export const SEED_CATEGORIES = [
  { id: 'cat_taxi', name: '打车', sort: 10, template: ['ct_itinerary', 'ct_payment', 'ct_invoice'] },
  { id: 'cat_train_plane', name: '火车/飞机', sort: 20, template: ['ct_itinerary', 'ct_payment', 'ct_invoice'] },
  { id: 'cat_hotel', name: '住宿', sort: 30, template: ['ct_invoice', 'ct_payment', 'ct_hotel:optional'] },
  { id: 'cat_food', name: '餐饮', sort: 40, template: ['ct_invoice', 'ct_payment'] },
  { id: 'cat_meeting', name: '会议', sort: 50, template: ['ct_invoice', 'ct_approval'] },
  { id: 'cat_office', name: '办公用品', sort: 60, template: ['ct_invoice', 'ct_payment'] },
  { id: 'cat_post', name: '邮寄', sort: 70, template: ['ct_invoice', 'ct_payment'] },
  { id: 'cat_other', name: '其他', sort: 80, template: ['ct_invoice'] },
];

export const SEED_CREDENTIAL_TYPES = [
  { id: 'ct_invoice', name: '发票', sort: 10 },
  { id: 'ct_itinerary', name: '行程单', sort: 20 },
  { id: 'ct_payment', name: '付款记录', sort: 30 },
  { id: 'ct_hotel', name: '酒店水单', sort: 40 },
  { id: 'ct_approval', name: '审批单', sort: 50 },
  { id: 'ct_reimbursement', name: '报销单', sort: 60 },
  { id: 'ct_other', name: '其他凭据', sort: 70 },
];

/** 报销汇总表的内置分类（城市间交通费是车船票/飞机票/保险退票费的统称，不单列一行）。days 表示按“天数”而不是“单据数量”统计。 */
export const SEED_REIMBURSE_CATEGORIES = [
  { id: 'rc_train_boat', name: '车、船票', sort: 10, mode: 'count' },
  { id: 'rc_flight', name: '飞机票', sort: 20, mode: 'count' },
  { id: 'rc_insurance', name: '保险费/退票费', sort: 30, mode: 'count' },
  { id: 'rc_city', name: '市内交通费', sort: 40, mode: 'count' },
  { id: 'rc_luggage', name: '行李托运费', sort: 50, mode: 'count' },
  { id: 'rc_hotel', name: '住宿费', sort: 60, mode: 'days' },
];

/**
 * 打开（或创建）SQLite 数据库并保证结构就绪。
 * 单文件模式：journal_mode=DELETE，避免 -wal/-shm 旁路文件。
 */
export function openDatabase(dbPath) {
  fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  const existed = fs.existsSync(dbPath) && fs.statSync(dbPath).size > 0;

  const db = new DatabaseSync(dbPath);
  db.exec('PRAGMA journal_mode = DELETE');
  db.exec('PRAGMA synchronous = FULL');
  db.exec('PRAGMA foreign_keys = ON');
  db.exec('PRAGMA busy_timeout = 5000');

  if (existed) {
    const rows = db.prepare('PRAGMA quick_check').all();
    const first = rows[0] ? Object.values(rows[0])[0] : 'ok';
    if (first !== 'ok') {
      db.close();
      throw new Error(`数据文件校验失败（${first}）。请从 data/backups 目录恢复备份后再试。`);
    }
  }

  const { user_version: version } = db.prepare('PRAGMA user_version').get();
  if (version === 0) {
    db.exec('BEGIN');
    try {
      db.exec(SCHEMA_SQL);
      seedDefaults(db);
      db.exec(`PRAGMA user_version = ${SCHEMA_VERSION}`);
      db.exec('COMMIT');
    } catch (err) {
      db.exec('ROLLBACK');
      db.close();
      throw err;
    }
  } else if (version > 0 && version < SCHEMA_VERSION) {
    migrateDatabase(db, version, dbPath);
  } else if (version > SCHEMA_VERSION) {
    db.close();
    throw new Error(`数据文件版本（v${version}）高于当前程序支持的版本（v${SCHEMA_VERSION}），请升级程序。`);
  }

  return db;
}

/** 逐版本升级；升级前先备份（遵循“先备份再加字段”）。 */
function migrateDatabase(db, fromVersion, dbPath) {
  const steps = [];
  if (fromVersion < 2) steps.push(migrateToV2);
  if (fromVersion < 3) steps.push(migrateToV3);

  const { n: hasData } = db.prepare('SELECT COUNT(*) AS n FROM projects').get();
  if (hasData > 0) {
    try {
      const backup = backupDatabase(db, path.join(path.dirname(dbPath), 'backups'), { label: 'migrate' });
      console.log(`[升级] 已备份数据到 ${backup.file}`);
    } catch (err) {
      console.warn(`[升级] 备份失败（继续升级）：${err.message}`);
    }
  }

  db.exec('BEGIN');
  try {
    for (const step of steps) step(db);
    db.exec(`PRAGMA user_version = ${SCHEMA_VERSION}`);
    db.exec('COMMIT');
  } catch (err) {
    db.exec('ROLLBACK');
    db.close();
    throw err;
  }
}

/** v1 → v2：新增报销分类表和条目上的报销分类 / 天数字段。 */
function migrateToV2(db) {
  // 只重放报销分类表（不能重放完整 SCHEMA_SQL：其中的索引引用了旧库还没有的列）。
  db.exec(REIMBURSE_TABLE_SQL);
  const columns = db.prepare('PRAGMA table_info(items)').all().map((row) => row.name);
  if (!columns.includes('reimburse_category_id')) {
    db.exec(
      'ALTER TABLE items ADD COLUMN reimburse_category_id TEXT REFERENCES reimburse_categories(id) ON DELETE SET NULL',
    );
  }
  if (!columns.includes('nights')) {
    db.exec('ALTER TABLE items ADD COLUMN nights INTEGER');
  }
  db.exec('CREATE INDEX IF NOT EXISTS idx_items_reimburse_cat ON items(reimburse_category_id)');
  seedReimburseDefaults(db);
}

/** v2 → v3：新增全局设置表（每天餐标）和项目上的餐标报销天数字段。 */
function migrateToV3(db) {
  db.exec(APP_SETTINGS_TABLE_SQL);
  const columns = db.prepare('PRAGMA table_info(projects)').all().map((row) => row.name);
  if (!columns.includes('meal_days')) {
    db.exec('ALTER TABLE projects ADD COLUMN meal_days INTEGER');
  }
  seedAppSettings(db);
}

function seedDefaults(db) {
  const now = new Date().toISOString();
  const insertType = db.prepare(
    'INSERT INTO credential_types (id, name, builtin, sort_order, created_at) VALUES (?, ?, 1, ?, ?)',
  );
  for (const type of SEED_CREDENTIAL_TYPES) insertType.run(type.id, type.name, type.sort, now);

  const insertCategory = db.prepare('INSERT INTO categories (id, name, sort_order, builtin) VALUES (?, ?, ?, 1)');
  for (const category of SEED_CATEGORIES) insertCategory.run(category.id, category.name, category.sort);

  const insertTemplate = db.prepare(
    'INSERT INTO category_requirements (category_id, credential_type_id, required, sort_order) VALUES (?, ?, ?, ?)',
  );
  for (const category of SEED_CATEGORIES) {
    category.template.forEach((entry, index) => {
      const [typeId, flag] = entry.split(':');
      insertTemplate.run(category.id, typeId, flag === 'optional' ? 0 : 1, index);
    });
  }

  seedReimburseDefaults(db);
  seedAppSettings(db);
}

/** 写入默认全局设置；使用 INSERT OR IGNORE，避免覆盖用户已改过的餐标。 */
function seedAppSettings(db) {
  db.prepare('INSERT OR IGNORE INTO app_settings (key, value) VALUES (?, ?)').run(
    'meal_rate_cents',
    String(DEFAULT_MEAL_RATE_CENTS),
  );
}

function seedReimburseDefaults(db) {
  const now = new Date().toISOString();
  const insert = db.prepare(
    'INSERT OR IGNORE INTO reimburse_categories (id, name, sort_order, builtin, count_mode, created_at) VALUES (?, ?, ?, 1, ?, ?)',
  );
  for (const category of SEED_REIMBURSE_CATEGORIES) insert.run(category.id, category.name, category.sort, category.mode, now);
}

/** 生成唯一备份文件（VACUUM INTO，得到完整独立的单文件副本）。 */
export function backupDatabase(db, backupDir, { label = 'manual' } = {}) {
  fs.mkdirSync(backupDir, { recursive: true });
  const base = `${label}-${timestampForFile()}`;
  let file = path.join(backupDir, `${base}.db`);
  let suffix = 1;
  while (fs.existsSync(file)) {
    file = path.join(backupDir, `${base}-${suffix}.db`);
    suffix += 1;
  }
  db.prepare('VACUUM INTO ?').run(file);
  const stat = fs.statSync(file);
  pruneBackups(backupDir, 10);
  return { file, sizeBytes: stat.size, mtime: stat.mtime.toISOString() };
}

export function listBackups(backupDir) {
  if (!fs.existsSync(backupDir)) return [];
  return fs
    .readdirSync(backupDir)
    .filter((name) => name.endsWith('.db'))
    .map((name) => {
      const file = path.join(backupDir, name);
      const stat = fs.statSync(file);
      return { name, sizeBytes: stat.size, mtime: stat.mtime.toISOString() };
    })
    .sort((a, b) => b.mtime.localeCompare(a.mtime));
}

function pruneBackups(backupDir, keep) {
  const files = listBackups(backupDir);
  for (const file of files.slice(keep)) {
    try {
      fs.rmSync(path.join(backupDir, file.name), { force: true });
    } catch {
      /* 清理失败不影响主流程 */
    }
  }
}

export function sha256(buffer) {
  return crypto.createHash('sha256').update(buffer).digest('hex');
}
