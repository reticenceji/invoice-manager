/**
 * 生成演示数据（仅用于验收/截图，写入独立的 *demo* 目录）。
 * 用法：node scripts/seed-demo.mjs [目录名，默认 data-demo]
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { openDatabase } from '../src/db.mjs';
import { createRepo } from '../src/repo.mjs';

const appDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const dirArg = process.argv[2] || 'data-demo';
const dir = path.resolve(appDir, dirArg);
if (!/demo/i.test(path.basename(dir))) {
  console.error('为安全起见，演示数据目录名必须包含 demo。');
  process.exit(1);
}

fs.rmSync(dir, { recursive: true, force: true });
fs.mkdirSync(dir, { recursive: true });
const dbPath = path.join(dir, 'invoice-manager.db');
const db = openDatabase(dbPath);
const repo = createRepo(db, { dbPath, backupDir: path.join(dir, 'backups') });

const PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',
  'base64',
);
const PDF = Buffer.from(
  `%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 44 >> stream
BT /F1 20 Tf 72 760 Td (Invoice demo PDF) Tj ET
endstream
endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
trailer << /Root 1 0 R >>
%%EOF
`,
  'utf8',
);

function attach(item, names, { png = false } = {}) {
  for (const name of names) {
    const requirement = item.requirements.find((req) => req.credentialName === name);
    if (!requirement) continue;
    const filename = `${name}-${item.title.replace(/[\\/:*?"<>|]/g, '')}.${png ? 'png' : 'pdf'}`;
    repo.addAttachment({
      itemId: item.id,
      credentialTypeId: requirement.credentialTypeId,
      filename,
      mime: png ? 'image/png' : 'application/pdf',
      data: png ? PNG : PDF,
    });
  }
}

/* ------------------------------------------------------------------ */
/* 项目一：杭州浙大出差                                                */
/* ------------------------------------------------------------------ */
const p1 = repo.createProject({
  name: '杭州浙大出差',
  start_date: '2026-11-10',
  end_date: '2026-11-12',
  content: '参加浙江大学紫金港校区合作会议，汇报项目进展并讨论下一阶段数据采集安排。',
  status: 'active',
});

const taxi1 = repo.createItem(p1.id, {
  title: '打车去紫金港',
  category_id: 'cat_taxi',
  expense_date: '2026-11-10',
  amount: '88.50',
  payee: '滴滴出行',
  note: '酒店到浙大紫金港校区',
  reimburse_status: 'pending',
  deadline: '2026-11-30',
});
attach(taxi1, ['行程单', '付款记录', '发票'], { png: true });
attach(taxi1, ['发票']);

const taxi2 = repo.createItem(p1.id, {
  title: '杭州东站打车到酒店',
  category_id: 'cat_taxi',
  expense_date: '2026-11-10',
  amount: '46.00',
  payee: '高德打车',
  note: '还缺付款记录与发票',
  reimburse_status: 'pending',
});
attach(taxi2, ['行程单'], { png: true });

repo.createItem(p1.id, {
  title: '住宿两晚（紫金港附近酒店）',
  category_id: 'cat_hotel',
  expense_date: '2026-11-10',
  amount: '680.00',
  payee: '杭州紫金港某酒店',
  note: '两晚含早',
  reimburse_status: 'submitted',
  deadline: '2026-12-05',
});
const hotel1 = repo.getProject(p1.id).items.find((item) => item.title.startsWith('住宿两晚'));
attach(hotel1, ['发票', '付款记录']);

const dinner = repo.createItem(p1.id, {
  title: '会议工作餐',
  category_id: 'cat_food',
  expense_date: '2026-11-11',
  amount: '128.00',
  payee: '浙大食堂',
  reimburse_status: 'pending',
});
attach(dinner, ['发票', '付款记录'], { png: true });

/* ------------------------------------------------------------------ */
/* 项目二：上海客户拜访                                                */
/* ------------------------------------------------------------------ */
const p2 = repo.createProject({
  name: '上海客户拜访',
  start_date: '2026-10-20',
  end_date: '2026-10-21',
  content: '拜访上海客户，确认合同细节与交付计划。',
  status: 'done',
});

repo.createItem(p2.id, {
  title: '高铁票（杭州东 → 上海虹桥）',
  category_id: 'cat_train_plane',
  expense_date: '2026-10-20',
  amount: '73.00',
  payee: '铁路 12306',
  note: '凭据尚未整理',
  reimburse_status: 'pending',
});
const hotel2 = repo.createItem(p2.id, {
  title: '上海住宿一晚',
  category_id: 'cat_hotel',
  expense_date: '2026-10-20',
  amount: '520.00',
  payee: '上海某酒店',
  reimburse_status: 'pending',
});
attach(hotel2, ['发票']);

const dinner2 = repo.createItem(p2.id, {
  title: '客户晚餐',
  category_id: 'cat_food',
  expense_date: '2026-10-20',
  amount: '356.00',
  payee: '某餐厅',
  reimburse_status: 'reimbursed',
});
attach(dinner2, ['发票', '付款记录'], { png: true });

/* ------------------------------------------------------------------ */
/* 项目三：办公用品采购（演示逾期提醒）                                */
/* ------------------------------------------------------------------ */
const p3 = repo.createProject({
  name: '办公用品采购',
  start_date: '2026-11-05',
  content: '采购显示器支架与键盘，改善工位。',
  status: 'done',
});
const office = repo.createItem(p3.id, {
  title: '显示器支架',
  category_id: 'cat_office',
  expense_date: '2026-11-05',
  amount: '199.00',
  payee: '京东',
  note: '还差付款记录，且已过报销截止日期',
  reimburse_status: 'pending',
  deadline: '2026-11-20',
});
attach(office, ['发票']);

db.close();
console.log(`演示数据已生成：${dbPath}`);
