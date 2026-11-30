import fs from 'node:fs';
import { spawn } from 'node:child_process';
import { loadConfig, VERSION } from './src/config.mjs';
import { openDatabase } from './src/db.mjs';
import { createRepo } from './src/repo.mjs';
import { createHttpServer } from './src/http.mjs';

process.title = '发票报销管家';

const config = loadConfig();
fs.mkdirSync(config.dataDir, { recursive: true });

let db;
try {
  db = openDatabase(config.dbPath);
} catch (err) {
  console.error(`[启动失败] ${err.message}`);
  process.exit(1);
}

const repo = createRepo(db, {
  dbPath: config.dbPath,
  backupDir: config.backupDir,
  maxUploadBytes: Math.round(config.maxUploadMB * 1024 * 1024),
});

if (config.autoBackup && repo.listProjects().length > 0) {
  try {
    const created = repo.maybeAutoBackup();
    if (created) console.log(`[备份] 已自动备份：${created.file}`);
  } catch (err) {
    console.warn(`[备份] 自动备份失败：${err.message}`);
  }
}

const server = createHttpServer({ config, repo, version: VERSION });

server.on('error', async (err) => {
  if (err.code === 'EADDRINUSE') {
    const url = `http://127.0.0.1:${config.port}`;
    try {
      const res = await fetch(`${url}/api/health`, { signal: AbortSignal.timeout(2000) });
      const data = await res.json();
      if (res.ok && data.ok) {
        console.log(`[提示] 发票报销管家已在运行：${url}`);
        if (config.openBrowser) openBrowser(url);
        closeDatabase();
        process.exit(0);
      }
    } catch {
      /* 端口被其他程序占用 */
    }
    console.error(`[启动失败] 端口 ${config.port} 已被其他程序占用。可修改 config.json 中的 port 后重试。`);
    closeDatabase();
    process.exit(1);
    return;
  }
  console.error(`[启动失败] ${err.message}`);
  closeDatabase();
  process.exit(1);
});

server.listen(config.port, config.host, () => {
  const actualPort = server.address().port;
  const url = `http://127.0.0.1:${actualPort}`;
  console.log('');
  console.log('  发票报销管家 v' + VERSION);
  console.log('  ─────────────────────────────────────────────');
  console.log(`  访问地址：${url}`);
  console.log(`  数据文件：${config.dbPath}`);
  console.log(`  附件上限：${config.maxUploadMB} MB / 个`);
  console.log('  提示：停止服务（Ctrl+C）后再进行云盘同步，避免同步到未写完的文件。');
  console.log('');
  if (config.openBrowser) openBrowser(url);
});

function openBrowser(url) {
  try {
    if (process.platform === 'win32') {
      spawn('cmd.exe', ['/c', 'start', '', url], { detached: true, stdio: 'ignore', windowsHide: true }).unref();
    } else if (process.platform === 'darwin') {
      spawn('open', [url], { detached: true, stdio: 'ignore' }).unref();
    } else {
      spawn('xdg-open', [url], { detached: true, stdio: 'ignore' }).unref();
    }
  } catch {
    console.warn(`无法自动打开浏览器，请手动访问：${url}`);
  }
}

let closing = false;
function closeDatabase() {
  try {
    db?.close();
  } catch {
    /* 已关闭 */
  }
}

function shutdown(signal) {
  if (closing) return;
  closing = true;
  console.log(`\n[退出] 收到 ${signal}，正在关闭…`);
  server.close(() => {
    closeDatabase();
    process.exit(0);
  });
  setTimeout(() => {
    closeDatabase();
    process.exit(0);
  }, 3000).unref();
}

process.on('SIGINT', () => shutdown('SIGINT'));
process.on('SIGTERM', () => shutdown('SIGTERM'));
process.on('uncaughtException', (err) => {
  console.error('[未捕获异常]', err);
});
process.on('unhandledRejection', (err) => {
  console.error('[未处理的 Promise 异常]', err);
});
