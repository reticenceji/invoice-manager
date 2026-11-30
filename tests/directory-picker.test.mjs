import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { buildPickerCommand } from '../src/directory-picker.mjs';
import { AppError } from '../src/errors.mjs';
import { postJson, startTestServer } from './helpers.mjs';

test('HTTP：目录选择接口支持选中、取消与错误提示', async () => {
  const calls = [];
  let mode = 'select';
  const s = await startTestServer({
    pickDirectory: async (options) => {
      calls.push(options);
      if (mode === 'cancel') return null;
      if (mode === 'error') {
        throw new AppError('当前系统没有可用的目录选择对话框（未找到 zenity/kdialog/yad），请手动输入路径。');
      }
      return '/tmp/已选择目录';
    },
  });
  try {
    const candidate = path.join(s.dir, '候选目录');
    fs.mkdirSync(candidate);

    const selected = await postJson(s.base, '/api/pick-directory', { initialDir: '候选目录' });
    assert.equal(selected.status, 200);
    assert.equal(selected.data.ok, true);
    assert.equal(selected.data.path, '/tmp/已选择目录');
    assert.equal(selected.data.canceled, false);
    assert.equal(calls[0].initialDir, candidate);
    assert.match(calls[0].title, /选择数据保存目录/);

    // 输入框里的目录不存在时，从当前数据目录开始浏览。
    const fallback = await postJson(s.base, '/api/pick-directory', { initialDir: '不存在' });
    assert.equal(fallback.status, 200);
    assert.equal(calls[1].initialDir, s.dir);

    mode = 'cancel';
    const canceled = await postJson(s.base, '/api/pick-directory', {});
    assert.equal(canceled.status, 200);
    assert.equal(canceled.data.path, null);
    assert.equal(canceled.data.canceled, true);

    mode = 'error';
    const failed = await postJson(s.base, '/api/pick-directory', {});
    assert.equal(failed.status, 400);
    assert.match(failed.data.error.message, /没有可用的目录选择对话框/);
  } finally {
    await s.close();
  }
});

test('目录选择命令：Windows 使用 PowerShell 编码脚本，macOS 使用 osascript', () => {
  const win = buildPickerCommand('win32', {
    initialDir: 'C:\\Users\\测试\\发票',
    title: '选择目录',
  });
  assert.match(win.command, /powershell(\.exe)?$/i);
  const encodedIndex = win.args.indexOf('-EncodedCommand');
  assert.ok(encodedIndex > 0);
  const script = Buffer.from(win.args[encodedIndex + 1], 'base64').toString('utf16le');
  assert.match(script, /FolderBrowserDialog/);
  assert.match(script, /INVOICE_PICK_DIR/);
  assert.equal(win.env.INVOICE_PICK_DIR, 'C:\\Users\\测试\\发票');
  assert.equal(win.env.INVOICE_PICK_TITLE, '选择目录');

  const mac = buildPickerCommand('darwin', {
    initialDir: '/Users/测试/发票',
    title: '选择目录',
  });
  assert.equal(mac.command, 'osascript');
  assert.ok(mac.args.includes('/Users/测试/发票'));
  assert.ok(mac.args.includes('选择目录'));
});
