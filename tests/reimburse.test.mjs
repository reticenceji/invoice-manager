import test from 'node:test';
import assert from 'node:assert/strict';
import { amountToChineseWords } from '../src/chinese-amount.mjs';
import { makeTempDb, postJson, patchJson, putJson, seedProject, startTestServer } from './helpers.mjs';

test('人民币大写：常见金额与跨段补零规则', () => {
  const cases = [
    [0, '零元整'],
    [5, '伍分'],
    [50, '伍角整'],
    [55, '伍角伍分'],
    [10, '壹角整'],
    [105, '壹元零伍分'],
    [1234, '壹拾贰元叁角肆分'],
    [73698, '柒佰叁拾陆元玖角捌分'],
    [10005, '壹佰元零伍分'],
    [10100, '壹佰零壹元整'],
    [11000, '壹佰壹拾元整'],
    [100000, '壹仟元整'],
    [130150, '壹仟叁佰零壹元伍角整'],
    [1200000, '壹万贰仟元整'],
    [1000200, '壹万零贰元整'],
    [105000000, '壹佰零伍万元整'],
    [100500000, '壹佰万零伍仟元整'],
    [1000500000, '壹仟万零伍仟元整'],
    [999999999, '玖佰玖拾玖万玖仟玖佰玖拾玖元玖角玖分'],
    [1002304500, '壹仟零贰万叁仟零肆拾伍元整'],
    [2000003000, '贰仟万零叁拾元整'],
    [10000000100, '壹亿零壹元整'],
  ];
  for (const [cents, expected] of cases) {
    assert.equal(amountToChineseWords(cents), expected, `分=${cents}`);
  }
  assert.equal(amountToChineseWords(-1), '');
  assert.equal(amountToChineseWords(1.5), '');
});

test('初始化：内置报销分类（城市间交通费为统称，不单列）', () => {
  const t = makeTempDb();
  try {
    const categories = t.repo.getBootstrap().reimbursementCategories;
    assert.deepEqual(
      categories.map((rc) => `${rc.name}:${rc.countMode}`),
      [
        '车、船票:count',
        '飞机票:count',
        '保险费/退票费:count',
        '市内交通费:count',
        '行李托运费:count',
        '住宿费:days',
      ],
    );
    assert.ok(categories.every((rc) => rc.builtin));
  } finally {
    t.cleanup();
  }
});

test('条目自动归类：按类别与标题/商户关键词', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const create = (data) => t.repo.createItem(project.id, { expense_date: '2026-11-10', ...data });

    assert.equal(create({ title: '打车去紫金港', category_id: 'cat_taxi' }).reimburseCategoryName, '市内交通费');
    assert.equal(create({ title: '高铁无锡-杭州', category_id: 'cat_train_plane' }).reimburseCategoryName, '车、船票');
    assert.equal(create({ title: '去程机票', payee: '中国国航', category_id: 'cat_train_plane' }).reimburseCategoryName, '飞机票');
    assert.equal(create({ title: '航班改签手续费', category_id: 'cat_train_plane' }).reimburseCategoryName, '保险费/退票费');
    assert.equal(create({ title: '行李托运', category_id: 'cat_other' }).reimburseCategoryName, '行李托运费');
    assert.equal(create({ title: '汉庭住宿', category_id: 'cat_hotel' }).reimburseCategoryName, '住宿费');
    assert.equal(create({ title: '会议餐费', category_id: 'cat_food' }).reimburseCategoryName, null);
  } finally {
    t.cleanup();
  }
});

test('条目报销分类与天数的显式设置与校验', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const hotel = t.repo.createItem(project.id, {
      title: '汉庭两晚',
      category_id: 'cat_hotel',
      expense_date: '2026-11-10',
      reimburse_category_id: 'rc_hotel',
      nights: 2,
    });
    assert.equal(hotel.reimburseCategoryName, '住宿费');
    assert.equal(hotel.nights, 2);

    assert.throws(
      () =>
        t.repo.createItem(project.id, {
          title: 'x',
          expense_date: '2026-11-10',
          reimburse_category_id: 'rc_hotel',
          nights: 0,
        }),
      /天数/,
    );
    assert.throws(
      () =>
        t.repo.createItem(project.id, {
          title: 'x',
          expense_date: '2026-11-10',
          reimburse_category_id: 'not-exists',
        }),
      /报销分类不存在/,
    );

    const cleared = t.repo.updateItem(hotel.id, { reimburse_category_id: null, nights: null });
    assert.equal(cleared.reimburseCategoryId, null);
    assert.equal(cleared.nights, null);
  } finally {
    t.cleanup();
  }
});

test('报销汇总：分类统计、天数、未分类与合计', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const create = (data) => t.repo.createItem(project.id, { expense_date: '2026-11-10', ...data });

    create({ title: '打车去紫金港', category_id: 'cat_taxi', amount: '35.5' });
    create({ title: '高铁', category_id: 'cat_train_plane', amount: '120' });
    create({ title: '机票', category_id: 'cat_train_plane', amount: '800' });
    create({ title: '汉庭住宿', category_id: 'cat_hotel', amount: '400', nights: 2 });
    create({ title: '汉庭住宿2', category_id: 'cat_hotel', amount: '200' }); // 默认 1 晚
    create({ title: '会议餐费', category_id: 'cat_food', amount: '66' }); // 未分类

    const summary = t.repo.reimburseSummary(project.id);
    const byName = new Map(summary.rows.map((row) => [row.name, row]));
    assert.equal(byName.get('市内交通费').itemCount, 1);
    assert.equal(byName.get('市内交通费').totalCents, 3550);
    assert.equal(byName.get('车、船票').itemCount, 1);
    assert.equal(byName.get('飞机票').itemCount, 1);
    assert.equal(byName.get('住宿费').itemCount, 2);
    assert.equal(byName.get('住宿费').nights, 3); // 2 + 默认 1
    assert.equal(byName.get('餐饮补助').nights, 3); // 项目 11-10 ~ 11-12 共 3 天
    assert.equal(byName.get('餐饮补助').totalCents, 30000);
    assert.equal(summary.unclassified.itemCount, 1);
    assert.equal(summary.unclassified.totalCents, 6600);
    assert.equal(summary.total.itemCount, 6);
    assert.equal(summary.total.itemsTotalCents, 162150);
    assert.equal(summary.total.mealCents, 30000);
    assert.equal(summary.total.totalCents, 192150);
    assert.equal(summary.total.totalAmountWords, '壹仟玖佰贰拾壹元伍角整');
    assert.equal(summary.total.projectTotalCents, 192150);
    assert.equal(summary.total.matchesProjectTotal, true);
    // 行号连续编号，餐饮补助作为项目级独立一行排在最后
    assert.deepEqual(summary.rows.map((row) => row.label), ['1', '2', '3', '4', '5', '6', '7']);
    assert.equal(summary.rows.at(-1).kind, 'meal');

    assert.throws(() => t.repo.reimburseSummary('not-exists'), /项目不存在/);
  } finally {
    t.cleanup();
  }
});

test('报销分类管理：新增、重命名、切换统计方式、删除', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const created = t.repo.createReimburseCategory({ name: '会议费', count_mode: 'count' });
    assert.equal(created.name, '会议费');

    assert.throws(() => t.repo.createReimburseCategory({ name: '飞机票' }), /已存在/); // 与内置重名
    assert.throws(() => t.repo.createReimburseCategory({ name: 'x', count_mode: 'bad' }), /统计方式/);

    const renamed = t.repo.updateReimburseCategory(created.id, { name: '会务费', count_mode: 'days' });
    assert.equal(renamed.name, '会务费');
    assert.equal(renamed.countMode, 'days');

    const item = t.repo.createItem(project.id, {
      title: '会场租赁',
      expense_date: '2026-11-10',
      reimburse_category_id: created.id,
      amount: '100',
    });
    const removed = t.repo.deleteReimburseCategory(created.id);
    assert.equal(removed.affectedItems, 1);
    // 删除后条目变回未分类
    assert.equal(t.repo.getItemDetail(item.id).reimburseCategoryId, null);

    assert.throws(() => t.repo.updateReimburseCategory(created.id, { name: 'x' }), /报销分类不存在/);
  } finally {
    t.cleanup();
  }
});

test('一键归类：把未分类条目按类别+关键词补齐', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    // 模拟旧数据：直接写库，条目没有报销分类
    t.repo.createItem(project.id, { title: '去无锡站', category_id: 'cat_taxi', expense_date: '2026-11-28' });
    t.repo.createItem(project.id, { title: '汉庭', category_id: 'cat_hotel', expense_date: '2026-11-30' });
    t.repo.createItem(project.id, { title: '无锡-杭州', category_id: 'cat_train_plane', expense_date: '2026-11-30' });
    t.repo.createItem(project.id, { title: '会议餐费', category_id: 'cat_food', expense_date: '2026-11-30' });
    t.repo.db
      .prepare('UPDATE items SET reimburse_category_id = NULL WHERE project_id = ?')
      .run(project.id);

    const result = t.repo.autoClassifyProjectItems(project.id);
    assert.equal(result.total, 4);
    assert.equal(result.updated, 3); // 餐费无法识别

    const summary = t.repo.reimburseSummary(project.id);
    assert.equal(summary.unclassified.itemCount, 1);
    const byName = new Map(summary.rows.map((row) => [row.name, row]));
    assert.equal(byName.get('市内交通费').itemCount, 1);
    assert.equal(byName.get('住宿费').itemCount, 1);
    assert.equal(byName.get('车、船票').itemCount, 1);

    assert.throws(() => t.repo.autoClassifyProjectItems('not-exists'), /项目不存在/);
  } finally {
    t.cleanup();
  }
});

test('一致性检查：汇总合计与项目总金额不符时标记（模拟数据损坏）', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo);
    const item = t.repo.createItem(project.id, {
      title: '打车去紫金港',
      category_id: 'cat_taxi',
      expense_date: '2026-11-10',
      amount: '35.5',
    });
    assert.equal(t.repo.reimburseSummary(project.id).total.matchesProjectTotal, true);

    // 模拟外部改库造成的数据损坏：关掉外键约束直接删掉被引用的分类，
    // 条目的 reimburse_category_id 变成“孤儿”，其金额既不在分类行也不在未分类行。
    t.db.exec('PRAGMA foreign_keys = OFF');
    t.db.prepare('DELETE FROM reimburse_categories WHERE id = ?').run(item.reimburseCategoryId);
    t.db.exec('PRAGMA foreign_keys = ON');

    const summary = t.repo.reimburseSummary(project.id);
    assert.equal(summary.total.projectTotalCents, 33550); // 条目 35.50 + 3 天餐补 300
    assert.equal(summary.total.totalCents, 30000); // 只剩餐补行，条目金额丢失
    assert.equal(summary.total.matchesProjectTotal, false);
  } finally {
    t.cleanup();
  }
});

test('餐饮补助：全局餐标、项目天数与汇总联动', () => {
  const t = makeTempDb();
  try {
    const project = seedProject(t.repo); // 11-10 ~ 11-12 共 3 天
    assert.equal(project.tripDays, 3);
    assert.equal(project.mealDaysCustom, null);
    assert.equal(project.mealDays, 3);
    assert.equal(project.mealRateCents, 10000);
    assert.equal(project.mealCents, 30000);
    assert.equal(project.itemsTotalCents, 0);
    assert.equal(project.totalCents, 30000);

    // 全局餐标修改后，所有项目立即按新标准计算
    assert.deepEqual(t.repo.updateMealRate('120'), { mealRateCents: 12000 });
    assert.equal(t.repo.getProject(project.id).mealCents, 36000);

    // 项目可单独覆盖天数；0 表示不计餐补
    assert.equal(t.repo.updateProject(project.id, { meal_days: 2 }).mealCents, 24000);
    const disabled = t.repo.updateProject(project.id, { meal_days: 0 });
    assert.equal(disabled.mealDaysCustom, 0);
    assert.equal(disabled.mealDays, 0);
    assert.equal(disabled.mealCents, 0);
    assert.equal(disabled.totalCents, 0);
    const zeroSummary = t.repo.reimburseSummary(project.id);
    assert.equal(zeroSummary.rows.some((row) => row.kind === 'meal'), false);
    assert.equal(zeroSummary.total.totalCents, 0);

    // 清空后回到“跟随出差天数”
    const restored = t.repo.updateProject(project.id, { meal_days: null });
    assert.equal(restored.mealDaysCustom, null);
    assert.equal(restored.mealDays, 3);

    // 没有结束日期的项目按 1 天计
    const oneDay = t.repo.createProject({ name: '当天往返', content: 'x', start_date: '2026-12-01' });
    assert.equal(oneDay.tripDays, 1);
    assert.equal(oneDay.mealCents, 12000);

    // 校验
    assert.throws(() => t.repo.updateMealRate(''), /不能为空/);
    assert.throws(() => t.repo.updateMealRate('abc'), /格式/);
    assert.throws(() => t.repo.updateProject(project.id, { meal_days: -1 }), /餐标报销天数/);
    assert.throws(() => t.repo.updateProject(project.id, { meal_days: 3651 }), /餐标报销天数/);

    // 汇总中包含餐补行，且合计与项目总金额一致
    const summary = t.repo.reimburseSummary(project.id);
    assert.equal(summary.meal.rateCents, 12000);
    assert.equal(summary.meal.days, 3);
    assert.equal(summary.rows.at(-1).name, '餐饮补助');
    assert.equal(summary.rows.at(-1).totalCents, 36000);
    assert.equal(summary.total.totalCents, 36000);
    assert.equal(summary.total.matchesProjectTotal, true);
  } finally {
    t.cleanup();
  }
});

test('HTTP：全局餐标设置生效并反映到项目总金额', async () => {
  const s = await startTestServer();
  try {
    const created = await postJson(s.base, '/api/projects', {
      name: '杭州浙大出差',
      start_date: '2026-11-10',
      end_date: '2026-11-12',
      content: '会议',
    });
    const projectId = created.data.project.id;
    assert.equal(created.data.project.mealCents, 30000);
    assert.equal(created.data.project.totalCents, 30000);

    const saved = await putJson(s.base, '/api/settings/meal', { meal_rate: '150.5' });
    assert.equal(saved.status, 200);
    assert.equal(saved.data.settings.mealRateCents, 15050);

    const boot = await (await fetch(`${s.base}/api/bootstrap`)).json();
    assert.equal(boot.settings.mealRateCents, 15050);

    const summary = await (await fetch(`${s.base}/api/projects/${projectId}/reimburse-summary`)).json();
    assert.equal(summary.meal.rateCents, 15050);
    assert.equal(summary.meal.cents, 45150);
    assert.equal(summary.total.totalCents, 45150);

    const patched = await patchJson(s.base, `/api/projects/${projectId}`, { meal_days: 2 });
    assert.equal(patched.data.project.mealDaysCustom, 2);
    assert.equal(patched.data.project.mealCents, 30100);
    assert.equal(patched.data.project.totalCents, 30100);

    const bad = await putJson(s.base, '/api/settings/meal', { meal_rate: 'abc' });
    assert.equal(bad.status, 400);
    const badDays = await patchJson(s.base, `/api/projects/${projectId}`, { meal_days: -2 });
    assert.equal(badDays.status, 400);
  } finally {
    await s.close();
  }
});

test('HTTP：报销汇总接口与 CSV 导出', async () => {
  const s = await startTestServer();
  try {
    const created = await postJson(s.base, '/api/projects', {
      name: '杭州浙大出差',
      start_date: '2026-11-10',
      content: '会议',
    });
    const projectId = created.data.project.id;
    const addItem = (body) =>
      postJson(s.base, `/api/projects/${projectId}/items`, { expense_date: '2026-11-10', ...body });

    await addItem({ title: '打车去紫金港', category_id: 'cat_taxi', amount: '35.5' });
    await addItem({ title: '机票', category_id: 'cat_train_plane', amount: '800' });
    await addItem({ title: '汉庭住宿', category_id: 'cat_hotel', amount: '400', nights: 2 });
    const food = await addItem({ title: '会议餐费', category_id: 'cat_food', amount: '66' });
    assert.equal(food.data.item.reimburseCategoryName, null);

    // 显式给条目设置报销分类
    const patched = await patchJson(s.base, `/api/items/${food.data.item.id}`, {
      reimburse_category_id: 'rc_luggage',
    });
    assert.equal(patched.data.item.reimburseCategoryName, '行李托运费');

    const summary = await (await fetch(`${s.base}/api/projects/${projectId}/reimburse-summary`)).json();
    assert.equal(summary.ok, true);
    const byName = new Map(summary.rows.map((row) => [row.name, row]));
    assert.equal(byName.get('住宿费').nights, 2);
    assert.equal(byName.get('行李托运费').itemCount, 1);
    // 项目没有结束日期，出差天数按 1 天计
    assert.equal(byName.get('餐饮补助').nights, 1);
    assert.equal(byName.get('餐饮补助').totalCents, 10000);
    assert.equal(summary.unclassified.itemCount, 0);
    assert.equal(summary.total.totalCents, 140150);

    const badCategory = await patchJson(s.base, `/api/items/${food.data.item.id}`, {
      reimburse_category_id: 'not-exists',
    });
    assert.equal(badCategory.status, 400);

    const csvRes = await fetch(`${s.base}/api/projects/${projectId}/reimburse-summary.csv`);
    assert.equal(csvRes.status, 200);
    assert.match(csvRes.headers.get('content-type'), /text\/csv/);
    assert.match(decodeURIComponent(csvRes.headers.get('content-disposition')), /报销汇总-\d{8}\.csv/);
    const csvBytes = Buffer.from(await csvRes.arrayBuffer());
    assert.deepEqual([...csvBytes.subarray(0, 3)], [0xef, 0xbb, 0xbf]);
    const csvText = csvBytes.toString('utf8');
    assert.ok(csvText.includes('杭州浙大出差'));
    assert.ok(csvText.includes('1. 车、船票'));
    assert.ok(csvText.includes('6. 住宿费,2 天,400.00'));
    assert.ok(csvText.includes('5. 行李托运费,1,66.00'));
    assert.ok(csvText.includes('7. 餐饮补助（100.00 元/天）,1 天,100.00'));
    assert.ok(csvText.includes('合计,,1401.50'));
    assert.ok(csvText.includes('合计金额（大写）,壹仟肆佰零壹元伍角整,'));

    const missing = await fetch(`${s.base}/api/projects/not-exists/reimburse-summary.csv`);
    assert.equal(missing.status, 404);

    const boot = await (await fetch(`${s.base}/api/bootstrap`)).json();
    assert.equal(boot.reimbursementCategories.length, 6);
  } finally {
    await s.close();
  }
});
