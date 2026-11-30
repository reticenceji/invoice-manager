import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { readConfigFileStrict, writeConfigFile } from '../src/config.mjs';

test('配置文件：原子写入、字段合并与损坏检测', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'invoice-config-'));
  const file = path.join(dir, 'config.json');
  try {
    assert.deepEqual(readConfigFileStrict(file), {});

    writeConfigFile({ dataDir: 'moved-data' }, file);
    assert.equal(readConfigFileStrict(file).dataDir, 'moved-data');

    writeConfigFile({ port: 9000 }, file);
    const merged = readConfigFileStrict(file);
    assert.equal(merged.dataDir, 'moved-data');
    assert.equal(merged.port, 9000);

    fs.writeFileSync(file, '{broken', 'utf8');
    assert.throws(() => readConfigFileStrict(file), /不是合法 JSON/);
    assert.throws(() => writeConfigFile({ dataDir: 'x' }, file), /不是合法 JSON/);
    assert.equal(fs.readFileSync(file, 'utf8'), '{broken');
    assert.deepEqual(
      fs.readdirSync(dir).filter((name) => name.endsWith('.tmp')),
      [],
    );
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
