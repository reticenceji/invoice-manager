import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  PDF_BYTES,
  patchJson,
  postJson,
  putJson,
  rawRequest,
  startTestServer,
  uploadAttachment,
} from './helpers.mjs';

test('HTTP：项目 → 条目 → 凭据附件 → 搜索/导出 的完整流程', async () => {
  const s = await startTestServer();
  try {
    const health = await (await fetch(`${s.base}/api/health`)).json();
    assert.equal(health.ok, true);

    const boot = await (await fetch(`${s.base}/api/bootstrap`)).json();
    assert.equal(boot.ok, true);
    assert.ok(boot.categories.length >= 8);
    assert.ok(boot.dataFile.endsWith('invoice-manager.db'));

    const created = await postJson(s.base, '/api/projects', {
      name: '杭州浙大出差',
      start_date: '2026-11-10',
      end_date: '2026-11-12',
      content: '参加浙江大学实验室合作会议，往返杭州。',
    });
    assert.equal(created.status, 201);
    const projectId = created.data.project.id;

    const itemRes = await postJson(s.base, `/api/projects/${projectId}/items`, {
      title: '打车去紫金港',
      category_id: 'cat_taxi',
      expense_date: '2026-11-10',
      amount: '88.5',
      payee: '滴滴出行',
      note: '会议报到',
    });
    assert.equal(itemRes.status, 201);
    const item = itemRes.data.item;
    assert.equal(item.requirements.length, 3);
    assert.equal(item.ready, false);

    const uploaded = [];
    for (const req of item.requirements) {
      const res = await uploadAttachment(
        s.base,
        `/api/items/${item.id}/attachments?credential_type_id=${req.credentialTypeId}`,
        { filename: `${req.credentialName}.pdf`, mime: 'application/pdf', bytes: PDF_BYTES },
      );
      assert.equal(res.status, 201);
      uploaded.push(res.data.attachment);
    }

    const detail = await (await fetch(`${s.base}/api/projects/${projectId}`)).json();
    assert.equal(detail.project.items[0].reqDone, 3);
    assert.equal(detail.project.items[0].ready, true);
    assert.equal(detail.project.requiredTotal, 3);

    const att = uploaded[0];
    const content = await fetch(`${s.base}/api/attachments/${att.id}`);
    assert.equal(content.status, 200);
    assert.equal(content.headers.get('content-type'), 'application/pdf');
    assert.equal(content.headers.get('x-content-type-options'), 'nosniff');
    assert.match(content.headers.get('content-disposition'), /filename\*=UTF-8''/);
    assert.deepEqual(Buffer.from(await content.arrayBuffer()), PDF_BYTES);

    const search = await (
      await fetch(`${s.base}/api/search?q=${encodeURIComponent('打车')}`)
    ).json();
    assert.equal(search.total, 1);
    assert.equal(search.rows[0].projectName, '杭州浙大出差');
    assert.equal(search.rows[0].amountCents, 8850);

    const csvRes = await fetch(`${s.base}/api/export.csv?q=${encodeURIComponent('打车')}`);
    assert.equal(csvRes.status, 200);
    assert.match(csvRes.headers.get('content-type'), /text\/csv/);
    assert.match(csvRes.headers.get('content-disposition'), /filename\*=UTF-8''/);
    const csvBytes = Buffer.from(await csvRes.arrayBuffer());
    assert.deepEqual([...csvBytes.subarray(0, 3)], [0xef, 0xbb, 0xbf]);
    const csvText = csvBytes.toString('utf8');
    assert.ok(csvText.includes('杭州浙大出差'));
    assert.ok(csvText.includes('打车去紫金港'));
    assert.ok(csvText.includes('88.50'));

    const dashboard = await (await fetch(`${s.base}/api/dashboard`)).json();
    assert.equal(dashboard.summary.pendingCount, 1);
    assert.equal(dashboard.summary.pendingAmountCents, 8850);
    assert.equal(dashboard.missingGroups.length, 0);

    const patched = await patchJson(s.base, `/api/items/${item.id}`, { reimburse_status: 'submitted' });
    assert.equal(patched.data.item.reimburseStatus, 'submitted');

    const deletion = await fetch(`${s.base}/api/attachments/${att.id}`, { method: 'DELETE' });
    assert.equal(deletion.status, 200);
    const afterDelete = await (await fetch(`${s.base}/api/projects/${projectId}`)).json();
    assert.equal(afterDelete.project.items[0].reqDone, 2);
    assert.equal(afterDelete.project.items[0].ready, false);

    const backup = await (await fetch(`${s.base}/api/backup`, { method: 'POST' })).json();
    assert.equal(backup.ok, true);
    assert.ok(fs.existsSync(backup.backup.file));
    assert.ok(fs.existsSync(path.join(s.dir, 'backups')));
    assert.equal(backup.backups.length, 1);
  } finally {
    await s.close();
  }
});

test('HTTP：校验错误、404/405 与安全防护', async () => {
  const s = await startTestServer();
  try {
    const badProject = await postJson(s.base, '/api/projects', {
      name: '缺少内容',
      start_date: '2026-01-01',
    });
    assert.equal(badProject.status, 400);
    assert.match(badProject.data.error.message, /项目内容/);

    const missing = await fetch(`${s.base}/api/projects/not-exists`);
    assert.equal(missing.status, 404);

    const methodNotAllowed = await fetch(`${s.base}/api/projects`, { method: 'PUT' });
    assert.equal(methodNotAllowed.status, 405);

    const badJson = await fetch(`${s.base}/api/projects`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: '{not json',
    });
    assert.equal(badJson.status, 400);

    const evilHost = await rawRequest({
      port: s.port,
      pathname: '/api/health',
      headers: { Host: 'evil.example.com' },
    });
    assert.equal(evilHost.status, 403);
    assert.match(evilHost.body, /仅允许从本机访问/);

    const evilOrigin = await rawRequest({
      port: s.port,
      method: 'POST',
      pathname: '/api/projects',
      headers: { 'Content-Type': 'application/json', Origin: 'http://evil.example.com' },
      body: JSON.stringify({ name: 'x', start_date: '2026-01-01', content: 'y' }),
    });
    assert.equal(evilOrigin.status, 403);
    assert.match(evilOrigin.body, /跨站/);

    const traversal = await rawRequest({ port: s.port, pathname: '/assets/..%2f..%2fserver.mjs' });
    assert.equal(traversal.status, 404);

    const unknownApi = await fetch(`${s.base}/api/nope`);
    assert.equal(unknownApi.status, 404);
  } finally {
    await s.close();
  }
});

test('HTTP：非法凭据操作与附件大小限制', async () => {
  const s = await startTestServer({ maxUploadMB: 0.001 });
  try {
    const created = await postJson(s.base, '/api/projects', {
      name: '限额测试',
      start_date: '2026-11-01',
      content: '测试附件上限',
    });
    const projectId = created.data.project.id;
    const itemRes = await postJson(s.base, `/api/projects/${projectId}/items`, {
      title: '大文件',
      category_id: 'cat_taxi',
      expense_date: '2026-11-01',
    });
    const item = itemRes.data.item;

    const tooLarge = await uploadAttachment(s.base, `/api/items/${item.id}/attachments`, {
      filename: 'big.pdf',
      mime: 'application/pdf',
      bytes: Buffer.alloc(4096, 1),
    });
    assert.equal(tooLarge.status, 413);
    assert.match(tooLarge.data.error.message, /超过限制/);

    const empty = await fetch(`${s.base}/api/items/${item.id}/attachments`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/pdf', 'X-Filename': encodeURIComponent('空.pdf') },
    });
    assert.equal(empty.status, 400);

    const duplicateRequirement = await postJson(s.base, `/api/items/${item.id}/requirements`, {
      credential_type_id: 'ct_invoice',
    });
    assert.equal(duplicateRequirement.status, 409);

    const usedType = await fetch(`${s.base}/api/credential-types/ct_invoice`, { method: 'DELETE' });
    assert.equal(usedType.status, 409);
    assert.match((await usedType.json()).error.message, /无法删除/);

    const badAmount = await postJson(s.base, `/api/projects/${projectId}/items`, {
      title: '金额错误',
      expense_date: '2026-11-02',
      amount: '12.345',
    });
    assert.equal(badAmount.status, 400);
    assert.match(badAmount.data.error.message, /金额/);
  } finally {
    await s.close();
  }
});

test('HTTP：类别的创建与删除', async () => {
  const s = await startTestServer();
  try {
    const created = await postJson(s.base, '/api/categories', { name: '加油费' });
    assert.equal(created.status, 201);
    assert.equal(created.data.category.name, '加油费');
    const id = created.data.category.id;

    const boot = await (await fetch(`${s.base}/api/bootstrap`)).json();
    const category = boot.categories.find((entry) => entry.id === id);
    assert.ok(category);
    assert.equal(category.itemCount, 0);

    const duplicate = await postJson(s.base, '/api/categories', { name: '加油费' });
    assert.equal(duplicate.status, 409);

    const put = await fetch(`${s.base}/api/categories/${id}/requirements`, {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ requirements: [{ credential_type_id: 'ct_invoice', required: true }] }),
    });
    assert.equal(put.status, 200);

    const deleted = await fetch(`${s.base}/api/categories/${id}`, { method: 'DELETE' });
    assert.equal(deleted.status, 200);
    const deletedData = await deleted.json();
    assert.equal(deletedData.affectedItems, 0);
    assert.equal(deletedData.removedRequirements, 1);

    const bootAfter = await (await fetch(`${s.base}/api/bootstrap`)).json();
    assert.equal(bootAfter.categories.some((entry) => entry.id === id), false);
  } finally {
    await s.close();
  }
});

test('HTTP：项目批量提交 / 批量报销', async () => {
  const s = await startTestServer();
  try {
    const created = await postJson(s.base, '/api/projects', {
      name: '批量状态项目',
      start_date: '2026-11-01',
      content: '批量更新报销状态',
    });
    const projectId = created.data.project.id;

    for (const [title, status] of [
      ['条目一', 'pending'],
      ['条目二', 'submitted'],
      ['条目三', 'reimbursed'],
    ]) {
      const res = await postJson(s.base, `/api/projects/${projectId}/items`, {
        title,
        category_id: 'cat_food',
        expense_date: '2026-11-02',
        reimburse_status: status,
      });
      assert.equal(res.status, 201);
    }

    const submitAll = await postJson(s.base, `/api/projects/${projectId}/bulk-status`, {
      status: 'submitted',
    });
    assert.equal(submitAll.status, 200);
    assert.equal(submitAll.data.updated, 1);
    let project = (await (await fetch(`${s.base}/api/projects/${projectId}`)).json()).project;
    assert.deepEqual(
      project.items.map((item) => item.reimburseStatus),
      ['submitted', 'submitted', 'reimbursed'],
    );

    const reimburseAll = await postJson(s.base, `/api/projects/${projectId}/bulk-status`, {
      status: 'reimbursed',
    });
    assert.equal(reimburseAll.data.updated, 2);
    project = (await (await fetch(`${s.base}/api/projects/${projectId}`)).json()).project;
    assert.ok(project.items.every((item) => item.reimburseStatus === 'reimbursed'));

    const invalid = await postJson(s.base, `/api/projects/${projectId}/bulk-status`, { status: 'pending' });
    assert.equal(invalid.status, 400);

    const missing = await postJson(s.base, '/api/projects/missing/bulk-status', { status: 'submitted' });
    assert.equal(missing.status, 404);
  } finally {
    await s.close();
  }
});

test('HTTP：前端修改数据目录（校验、写 config.json、复制当前数据）', async () => {
  const s = await startTestServer();
  try {
    const boot0 = await (await fetch(`${s.base}/api/bootstrap`)).json();
    assert.ok(boot0.configFile.endsWith('config.json'));
    assert.equal(boot0.activeDataDir, s.dir);
    assert.equal(boot0.configuredDataDir, null);

    const empty = await putJson(s.base, '/api/settings/data-dir', { dataDir: '' });
    assert.equal(empty.status, 400);
    assert.match(empty.data.error.message, /不能为空/);

    const fileTarget = path.join(s.dir, 'not-a-dir');
    fs.writeFileSync(fileTarget, 'x');
    const invalid = await putJson(s.base, '/api/settings/data-dir', { dataDir: fileTarget });
    assert.equal(invalid.status, 400);
    assert.match(invalid.data.error.message, /不是目录/);

    const saved = await putJson(s.base, '/api/settings/data-dir', {
      dataDir: 'moved-data',
      copyCurrent: true,
    });
    assert.equal(saved.status, 200);
    assert.equal(saved.data.savedDataDir, 'moved-data');
    assert.equal(saved.data.resolvedDataDir, path.join(s.dir, 'moved-data'));
    assert.equal(saved.data.copied, true);
    assert.ok(fs.existsSync(path.join(s.dir, 'moved-data', 'invoice-manager.db')));

    const configText = fs.readFileSync(path.join(s.dir, 'config.json'), 'utf8');
    assert.match(configText, /"dataDir": "moved-data"/);

    const boot1 = await (await fetch(`${s.base}/api/bootstrap`)).json();
    assert.equal(boot1.configuredDataDir, 'moved-data');
    assert.equal(boot1.configuredResolvedDataDir, path.join(s.dir, 'moved-data'));
    assert.equal(boot1.activeDataDir, s.dir);
    assert.equal(boot1.dataFile, path.join(s.dir, 'invoice-manager.db'));

    const targetDb = path.join(s.dir, 'moved-data', 'invoice-manager.db');
    const before = fs.statSync(targetDb).mtimeMs;
    const again = await putJson(s.base, '/api/settings/data-dir', {
      dataDir: 'moved-data',
      copyCurrent: true,
    });
    assert.equal(again.status, 200);
    assert.equal(again.data.targetHasDatabase, true);
    assert.equal(again.data.copied, false);
    assert.equal(fs.statSync(targetDb).mtimeMs, before);
  } finally {
    await s.close();
  }
});
