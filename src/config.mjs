import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const APP_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const HOME_DIR = process.env.INVOICE_HOME ? path.resolve(process.env.INVOICE_HOME) : APP_DIR;
export const CONFIG_PATH = process.env.INVOICE_CONFIG
  ? path.resolve(process.env.INVOICE_CONFIG)
  : path.join(HOME_DIR, 'config.json');
export const VERSION = '1.5.0';

const DEFAULTS = {
  dataDir: 'data',
  port: 8737,
  openBrowser: true,
  autoBackup: true,
  maxUploadMB: 50,
  host: '127.0.0.1',
};

/**
 * 配置优先级：环境变量 > config.json > 默认值。
 * 相对路径相对 HOME_DIR 解析（源码运行时就是程序目录；便携版是 exe 所在目录）。
 */
export function loadConfig() {
  const fileConfig = readConfigFile(CONFIG_PATH);
  const cfg = { ...DEFAULTS, ...fileConfig };

  const env = process.env;
  if (env.INVOICE_DATA_DIR) cfg.dataDir = env.INVOICE_DATA_DIR;
  if (env.INVOICE_PORT !== undefined && env.INVOICE_PORT !== '') cfg.port = Number(env.INVOICE_PORT);
  if (env.INVOICE_NO_OPEN === '1') cfg.openBrowser = false;
  if (env.INVOICE_AUTO_BACKUP === '0') cfg.autoBackup = false;
  if (env.INVOICE_MAX_UPLOAD_MB) cfg.maxUploadMB = Number(env.INVOICE_MAX_UPLOAD_MB);

  if (!Number.isInteger(cfg.port) || cfg.port < 0 || cfg.port > 65535) {
    throw new Error(`端口配置无效：${cfg.port}`);
  }
  if (!Number.isFinite(cfg.maxUploadMB) || cfg.maxUploadMB <= 0) cfg.maxUploadMB = DEFAULTS.maxUploadMB;

  cfg.homeDir = HOME_DIR;
  cfg.configFile = CONFIG_PATH;
  cfg.envDataDir = env.INVOICE_DATA_DIR ? String(env.INVOICE_DATA_DIR) : null;
  cfg.configuredDataDir = typeof fileConfig.dataDir === 'string' ? fileConfig.dataDir : null;

  cfg.dataDir = path.isAbsolute(String(cfg.dataDir))
    ? path.normalize(String(cfg.dataDir))
    : path.resolve(cfg.homeDir, String(cfg.dataDir));
  cfg.dbPath = path.join(cfg.dataDir, 'invoice-manager.db');
  cfg.backupDir = path.join(cfg.dataDir, 'backups');
  cfg.webDir = path.join(APP_DIR, 'web');
  cfg.dataDirConfigured = Boolean(fileConfig.dataDir || env.INVOICE_DATA_DIR);
  return cfg;
}

/** 宽松读取：配置损坏时返回空对象，保证程序仍能启动。 */
export function readConfigFile(file = CONFIG_PATH) {
  try {
    return readConfigFileStrict(file);
  } catch (err) {
    console.warn(`[配置] ${file} 解析失败，已忽略：${err.message}`);
    return {};
  }
}

/** 严格读取：用于“保存数据目录”等不能静默覆盖配置的场景。 */
export function readConfigFileStrict(file = CONFIG_PATH) {
  if (!fs.existsSync(file)) return {};
  const text = fs.readFileSync(file, 'utf8');
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    throw new Error(`配置文件不是合法 JSON：${err.message}`);
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error('配置文件必须是 JSON 对象');
  }
  return parsed;
}

/** 原子写入：合并已有字段，保留未知配置，避免写一半损坏。 */
export function writeConfigFile(patch, file = CONFIG_PATH) {
  const current = readConfigFileStrict(file);
  const next = { ...current, ...patch };
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const temp = path.join(path.dirname(file), `.${path.basename(file)}.${process.pid}.${Date.now()}.tmp`);
  fs.writeFileSync(temp, `${JSON.stringify(next, null, 2)}\n`, 'utf8');
  fs.renameSync(temp, file);
  return next;
}

/** 本地日期 YYYY-MM-DD（避免 toISOString 在月初/月末跨时区偏移）。 */
export function localDateString(date = new Date()) {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, '0');
  const d = String(date.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
}

export function localMonthString(date = new Date()) {
  return localDateString(date).slice(0, 7);
}

export function timestampForFile(date = new Date()) {
  const pad = (n) => String(n).padStart(2, '0');
  return `${localDateString(date).replace(/-/g, '')}-${pad(date.getHours())}${pad(date.getMinutes())}${pad(date.getSeconds())}`;
}
