import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { openDatabase } from '../src/db.mjs';
import { localMonthString } from '../src/config.mjs';
import { PNG_BYTES, makeTempDb, seedProject } from './helpers.mjs';

test('初始化：内置类别、凭据类型和类别模板', () => {
  const t = makeTempDb();
  try {
    const boot = t.repo.getBootstrap();
    assert.equal(boot.categories.length, 8);
    assert.equal(boot.credentialTypes.length, 7);
    const taxi = boot.categories.find((category) => category.name === '打车');
    assert.deepEqual(
      taxi.requirements.map((req) => req.credentialName),
      ['行程单', '付款记录', '发票'],
    );
    assert.ok(taxi.requirements.every((req) => req.required));
    const hotel = boot.categories.find((category) => category.name === '住宿');
    assert.equal(hotel.requirements.find((req) => req.credentialName === '酒店水单').required, false);
    assert.ok(boot.dataFile.endsWith('invoice-manager.db'));
  } finally {
    t.cleanup();
  }
});

test('项目：创建、校验、更新与列表统计', () => {
  const t = makeTempDb();
  try {
    assert.throws(() => t.repo.createProject({ name: '', content: 'x', start_date: '2026-01-01' }), /项目名称/);
    assert.throws(() => t.repo.createProject({ name: 'x', content: '', start_date: '2026-01-01' }), /项目内容/);
    assert.throws(
      () => t.repo.createProject({ name: 'x', content: 'y', start_date: '2026-02-01', end_date: '2026-01-01' }),
      /结束日期/,
    );
    assert.throws(
      () => t.repo.createProject({ name: 'x', content: 'y', start_date: '2026-02-30' }),
      /有效日期/,
    );

    const project = seedProject(t.repo);
    assert.equal(project.name, '杭州浙大出差');
    assert.equal(project.itemCount, 0);

    t.repo.createItem(project.id, {
      title: '打车去紫金港',
      category_id: 'cat_taxi',
      expense_date: '2026-11-10',
      amount: '1,234.5',
      payee: '滴滴出行',
    });
    const list = t.repo.listProjects({ q: '浙大' });
    assert.equal(list.length, 1);
    assert.equal(list[0].itemCount, 1);
    // 11-10 ~ 11-12 共 3 天，默认餐标 100 元/天，项目总金额包含餐补。
    assert.equal(list[0].itemsTotalCents, 123450);
    assert.equal(list[0].mealDays, 3);
    assert.equal(list[0].mealRateCents, 10000);
    assert.equal(list[0].mealCents, 30000);
    assert.equal(list[0].totalCents, 153450);

    const updated = t.repo.updateProject(project.id, { status: 'done', end_date: '2026-11-13' });
    assert.equal(updated.status, 'done');
    assert.equal(updated.endDate, '2026-11-13');
    assert.equal(t.repo.listProjects({ status: 'active' }).length, 0);
    assert.equal(t.repo.listProjects({ status: 'done' }).length, 1);
  } finally {
    t.cleanup();
  }
});

test('条目：按类别模板生成凭据要求，附件满足后自动齐备', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const item = t.repo.createItem(project.id, {
      title: '打车去紫金港',
      category_id: 'cat_taxi',
      expense_date: '2026-11-10',
      amount: '123.50',
      payee: '滴滴出行',
    });
    assert.equal(item.requirements.length, 3);
    assert.equal(item.amountCents, 12350);
    assert.equal(item.reqDone, 0);
    assert.equal(item.ready, false);

    for (const req of item.requirements) {
      t.repo.addAttachment({
        itemId: item.id,
        credentialTypeId: req.credentialTypeId,
        filename: `${req.credentialName}.pdf`,
        mime: 'application/pdf',
        data: PNG_BYTES,
      });
    }
    const refreshed = t.repo.getItemDetail(item.id);
    assert.equal(refreshed.reqDone, 3);
    assert.equal(refreshed.ready, true);
    assert.equal(refreshed.attachmentCount, 3);

    const projectAfter = t.repo.getProject(project.id);
    assert.equal(projectAfter.missingRequired, 0);
    assert.equal(projectAfter.requiredDone, 3);
    assert.equal(projectAfter.readyItems, 1);
  } finally {
    t.cleanup();
  }
});

test('条目：金额/日期/类别校验，手工标记齐备与要求增删', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    assert.throws(
      () => t.repo.createItem(project.id, { title: 'x', category_id: 'cat_taxi', expense_date: '2026-11-10', amount: '1.234' }),
      /金额格式/,
    );
    assert.throws(
      () => t.repo.createItem(project.id, { title: 'x', category_id: 'cat_taxi', expense_date: '2026-11-31' }),
      /有效日期/,
    );
    assert.throws(
      () => t.repo.createItem(project.id, { title: 'x', category_id: 'cat_unknown', expense_date: '2026-11-10' }),
      /类别不存在/,
    );

    const item = t.repo.createItem(project.id, {
      title: '会议室租用',
      category_id: 'cat_meeting',
      expense_date: '2026-11-11',
    });
    assert.deepEqual(item.requirements.map((req) => req.credentialName), ['发票', '审批单']);

    const [first] = item.requirements;
    const manual = t.repo.updateRequirement(first.id, { satisfied_manual: true });
    assert.equal(manual.item.reqDone, 1);
    assert.equal(manual.item.requirements.find((req) => req.id === first.id).satisfied, true);

    const added = t.repo.addRequirement(item.id, { name: '电子签收单', required: false });
    assert.equal(added.item.requirements.length, 3);
    assert.equal(added.item.requirements[2].credentialName, '电子签收单');
    assert.equal(added.item.requirements[2].required, false);
    assert.throws(() => t.repo.addRequirement(item.id, { name: '电子签收单' }), /已存在/);

    const removed = t.repo.deleteRequirement(added.item.requirements[0].id);
    assert.equal(removed.item.requirements.length, 2);
    assert.equal(removed.item.ready, false);
  } finally {
    t.cleanup();
  }
});

test('附件：删除要求后附件保留为“其他附件”，删除条目级联清理', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const item = t.repo.createItem(project.id, {
      title: '打车',
      category_id: 'cat_taxi',
      expense_date: '2026-11-10',
    });
    const req = item.requirements[0];
    const attachment = t.repo.addAttachment({
      itemId: item.id,
      credentialTypeId: req.credentialTypeId,
      filename: '行程单.png',
      mime: 'image/png',
      data: PNG_BYTES,
    });

    t.repo.deleteRequirement(req.id);
    const after = t.repo.getItemDetail(item.id);
    assert.equal(after.requirements.length, 2);
    assert.equal(after.otherAttachments.length, 1);
    assert.equal(after.otherAttachments[0].id, attachment.id);

    t.repo.deleteItem(item.id);
    assert.equal(t.repo.getItemDetail(item.id), null);
    assert.equal(t.repo.getAttachment(attachment.id), null);
  } finally {
    t.cleanup();
  }
});

test('搜索：中文、通配符转义、筛选与合计', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const taxi = t.repo.createItem(project.id, {
      title: '打车去紫金港',
      category_id: 'cat_taxi',
      expense_date: '2026-11-10',
      amount: '88.00',
      payee: '滴滴出行',
      note: '100% 公务',
    });
    const food = t.repo.createItem(project.id, {
      title: '工作餐',
      category_id: 'cat_food',
      expense_date: '2026-11-11',
      amount: '66.50',
      payee: '食堂',
      reimburse_status: 'submitted',
    });
    assert.ok(taxi && food);

    const byName = t.repo.search({ q: '打车' });
    assert.equal(byName.total, 1);
    assert.equal(byName.rows[0].title, '打车去紫金港');
    assert.equal(byName.totalAmountCents, 8800);

    const byPercent = t.repo.search({ q: '100%' });
    assert.equal(byPercent.total, 1);

    const byProject = t.repo.search({ q: '浙大' });
    assert.equal(byProject.total, 2);

    const missing = t.repo.search({ evidence: 'missing' });
    assert.equal(missing.total, 2);
    assert.ok(missing.rows.every((row) => row.missingNames.length > 0));

    t.repo.addAttachment({
      itemId: taxi.id,
      credentialTypeId: 'ct_invoice',
      filename: '发票.pdf',
      mime: 'application/pdf',
      data: PNG_BYTES,
    });
    const partial = t.repo.search({ q: '打车', evidence: 'missing' });
    assert.equal(partial.total, 1);
    assert.deepEqual(partial.rows[0].missingNames.sort(), ['付款记录', '行程单'].sort());

    const range = t.repo.search({ from: '2026-11-11', to: '2026-11-30' });
    assert.equal(range.total, 1);
    assert.equal(range.rows[0].title, '工作餐');

    const byStatus = t.repo.search({ reimburse_status: 'submitted' });
    assert.equal(byStatus.total, 1);

    assert.throws(() => t.repo.search({ from: '2026-12-01', to: '2026-11-01' }), /日期区间/);
  } finally {
    t.cleanup();
  }
});

test('统计：概览的待补、待报销、月度支出与逾期', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    t.repo.createItem(project.id, {
      title: '打车',
      category_id: 'cat_taxi',
      expense_date: `${localMonthString()}-05`,
      amount: '100',
      deadline: '2026-11-20',
    });
    const data = t.repo.dashboard();
    assert.equal(data.summary.pendingCount, 1);
    assert.equal(data.summary.pendingAmountCents, 10000);
    assert.equal(data.summary.missingItems, 1);
    assert.equal(data.missingGroups.length, 1);
    assert.ok(data.missingGroups[0].items[0].missingNames.length === 3);
  } finally {
    t.cleanup();
  }
});

test('凭据类型与类别模板：增删改与引用保护', () => {
  const t = makeTempDb();
  try {
    assert.throws(() => t.repo.deleteCredentialType('ct_invoice'), /无法删除/);
    const custom = t.repo.createCredentialType({ name: '电子签收单' });
    assert.equal(custom.name, '电子签收单');
    assert.throws(() => t.repo.createCredentialType({ name: '电子签收单' }), /已存在/);
    t.repo.updateCredentialType(custom.id, { name: '签收单' });
    assert.equal(t.repo.getBootstrap().credentialTypes.find((type) => type.id === custom.id).name, '签收单');
    t.repo.deleteCredentialType(custom.id);
    assert.equal(t.repo.getBootstrap().credentialTypes.some((type) => type.id === custom.id), false);

    const project = seedProject(t.repo);
    t.repo.setCategoryRequirements('cat_food', [
      { credential_type_id: 'ct_invoice', required: true },
      { credential_type_id: 'ct_approval', required: false },
    ]);
    const item = t.repo.createItem(project.id, {
      title: '工作餐',
      category_id: 'cat_food',
      expense_date: '2026-11-11',
    });
    assert.deepEqual(
      item.requirements.map((req) => [req.credentialName, req.required]),
      [
        ['发票', true],
        ['审批单', false],
      ],
    );
    assert.equal(t.repo.getBootstrap().categories.find((category) => category.id === 'cat_food').requirements.length, 2);
  } finally {
    t.cleanup();
  }
});

test('备份：VACUUM INTO 生成可独立打开的单文件副本', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const backup = t.repo.backup('manual');
    assert.ok(fs.existsSync(backup.file));
    const header = fs.readFileSync(backup.file).subarray(0, 15).toString();
    assert.equal(header, 'SQLite format 3');

    const restored = openDatabase(backup.file);
    try {
      const row = restored.prepare('SELECT COUNT(*) AS n FROM projects').get();
      assert.equal(row.n, 1);
      assert.equal(restored.prepare('SELECT name FROM projects').get().name, project.name);
    } finally {
      restored.close();
    }
    assert.equal(t.repo.listBackups().length, 1);
  } finally {
    t.cleanup();
  }
});

test('数据文件：事务后不产生 -wal / -shm 旁路文件', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    t.repo.createItem(project.id, {
      title: '打车',
      category_id: 'cat_taxi',
      expense_date: '2026-11-10',
      amount: '10',
    });
    t.repo.addAttachment({
      itemId: t.repo.getProject(project.id).items[0].id,
      filename: 'a.png',
      mime: 'image/png',
      data: PNG_BYTES,
    });
    const files = fs.readdirSync(t.dir);
    assert.deepEqual(files.filter((name) => /-(wal|shm|journal)$/.test(name)), []);
    assert.ok(files.includes('invoice-manager.db'));
    assert.ok(path.isAbsolute(t.dbPath));
  } finally {
    t.cleanup();
  }
});

test('类别：新增与删除（条目转为未分类、默认凭据一并删除）', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const category = t.repo.createCategory({ name: '加油费' });
    assert.equal(category.name, '加油费');
    assert.equal(category.builtin, false);
    assert.equal(category.itemCount, 0);
    assert.throws(() => t.repo.createCategory({ name: '加油费' }), /已存在/);
    assert.throws(() => t.repo.createCategory({ name: '' }), /类别名称不能为空/);

    t.repo.setCategoryRequirements(category.id, [{ credential_type_id: 'ct_invoice', required: true }]);
    const item = t.repo.createItem(project.id, {
      title: '自驾油费',
      category_id: category.id,
      expense_date: '2026-11-11',
      amount: '200',
    });
    assert.equal(item.requirements.length, 1);
    assert.equal(item.categoryName, '加油费');

    const result = t.repo.deleteCategory(category.id);
    assert.equal(result.affectedItems, 1);
    assert.equal(result.removedRequirements, 1);
    assert.equal(t.repo.getBootstrap().categories.some((entry) => entry.id === category.id), false);

    const refreshed = t.repo.getItemDetail(item.id);
    assert.equal(refreshed.categoryId, null);
    assert.equal(refreshed.categoryName, null);
    assert.equal(refreshed.requirements.length, 1, '条目自身的凭据要求应保留');
    assert.equal(t.repo.search({ q: '油费' }).total, 1);
    assert.throws(() => t.repo.deleteCategory(category.id), /不存在/);
    assert.throws(() => t.repo.setCategoryRequirements(category.id, []), /类别不存在/);
  } finally {
    t.cleanup();
  }
});

test('升级：v2 数据文件自动补上全局餐标与项目餐补天数', () => {
  const t = makeTempDb();
  try {
    seedProject(t.repo);
    // 构造 v2 数据文件：去掉 v3 才引入的全局设置表和项目餐补天数列。
    t.db.exec('DROP TABLE app_settings');
    t.db.exec('ALTER TABLE projects DROP COLUMN meal_days');
    t.db.exec('PRAGMA user_version = 2');
    t.db.close();

    const db = openDatabase(t.dbPath);
    try {
      assert.equal(db.prepare('PRAGMA user_version').get().user_version, 3);
      const columns = db.prepare('PRAGMA table_info(projects)').all().map((row) => row.name);
      assert.ok(columns.includes('meal_days'));
      const setting = db.prepare("SELECT value FROM app_settings WHERE key = 'meal_rate_cents'").get();
      assert.equal(setting.value, '10000');
      assert.equal(db.prepare('SELECT COUNT(*) AS n FROM projects').get().n, 1);
    } finally {
      db.close();
    }
  } finally {
    t.cleanup();
  }
});

test('项目批量状态：全部提交只推进待报销，全部报销推进未报销', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const pending = t.repo.createItem(project.id, {
      title: '待报销',
      category_id: 'cat_food',
      expense_date: '2026-11-10',
    });
    const submitted = t.repo.createItem(project.id, {
      title: '已提交',
      category_id: 'cat_food',
      expense_date: '2026-11-10',
      reimburse_status: 'submitted',
    });
    const reimbursed = t.repo.createItem(project.id, {
      title: '已报销',
      category_id: 'cat_food',
      expense_date: '2026-11-10',
      reimburse_status: 'reimbursed',
    });

    const first = t.repo.bulkUpdateItemStatus(project.id, 'submitted');
    assert.equal(first.updated, 1);
    assert.equal(t.repo.getItemDetail(pending.id).reimburseStatus, 'submitted');
    assert.equal(t.repo.getItemDetail(submitted.id).reimburseStatus, 'submitted');
    assert.equal(t.repo.getItemDetail(reimbursed.id).reimburseStatus, 'reimbursed');

    const second = t.repo.bulkUpdateItemStatus(project.id, 'submitted');
    assert.equal(second.updated, 0);

    const third = t.repo.bulkUpdateItemStatus(project.id, 'reimbursed');
    assert.equal(third.updated, 2);
    for (const id of [pending.id, submitted.id, reimbursed.id]) {
      assert.equal(t.repo.getItemDetail(id).reimburseStatus, 'reimbursed');
    }

    assert.throws(() => t.repo.bulkUpdateItemStatus(project.id, 'pending'), /报销状态/);
    assert.throws(() => t.repo.bulkUpdateItemStatus('missing-project', 'submitted'), /项目不存在/);
  } finally {
    t.cleanup();
  }
});
