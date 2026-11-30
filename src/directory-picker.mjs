import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { AppError } from './errors.mjs';

const PICK_TIMEOUT_MS = 10 * 60 * 1000;
const DEFAULT_TITLE = '选择数据保存目录';

const WINDOWS_SCRIPT = `
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms | Out-Null
[System.Windows.Forms.Application]::EnableVisualStyles()
$dialog = New-Object System.Windows.Forms.FolderBrowserDialog
$title = '${DEFAULT_TITLE}'
if ($env:INVOICE_PICK_TITLE) { $title = $env:INVOICE_PICK_TITLE }
$dialog.Description = $title
$dialog.ShowNewFolderButton = $true
if ($env:INVOICE_PICK_DIR -and [System.IO.Directory]::Exists($env:INVOICE_PICK_DIR)) {
  $dialog.SelectedPath = $env:INVOICE_PICK_DIR
}
# 一个居中、不可见的置顶窗口，确保对话框出现在浏览器前面。
$owner = New-Object System.Windows.Forms.Form
$owner.TopMost = $true
$owner.ShowInTaskbar = $false
$owner.FormBorderStyle = [System.Windows.Forms.FormBorderStyle]::None
$owner.StartPosition = [System.Windows.Forms.FormStartPosition]::CenterScreen
$owner.Size = New-Object System.Drawing.Size(1, 1)
$owner.Opacity = 0
$owner.Show()
$result = $dialog.ShowDialog($owner)
$owner.Close()
if ($result -eq [System.Windows.Forms.DialogResult]::OK) {
  [Console]::Out.Write([Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($dialog.SelectedPath)))
}
`.trim();

function encodePowerShell(script) {
  // -EncodedCommand 需要 UTF-16LE 的 Base64，可避免中文路径和引号转义问题。
  return Buffer.from(script, 'utf16le').toString('base64');
}

function findCommand(name) {
  const dirs = String(process.env.PATH || '')
    .split(path.delimiter)
    .filter(Boolean);
  for (const dir of dirs) {
    const candidate = path.join(dir, name);
    try {
      fs.accessSync(candidate, fs.constants.X_OK);
      return candidate;
    } catch {
      /* 继续找下一个目录 */
    }
  }
  return null;
}

function withTrailingSeparator(dir) {
  if (!dir) return dir;
  return dir.endsWith(path.sep) ? dir : `${dir}${path.sep}`;
}

function resolvePowerShell() {
  const root = process.env.SystemRoot || process.env.WINDIR;
  if (root) {
    const candidate = path.join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
    if (fs.existsSync(candidate)) return candidate;
  }
  return 'powershell.exe';
}

/**
 * 构造各平台的目录选择命令，方便单独测试；实际执行在 pickDirectory 中。
 * 返回 { command, args, env }；Linux 未安装对话框程序时抛 AppError。
 */
export function buildPickerCommand(platform, { initialDir = '', title = DEFAULT_TITLE } = {}) {
  if (platform === 'win32') {
    return {
      command: resolvePowerShell(),
      args: ['-NoProfile', '-NonInteractive', '-STA', '-EncodedCommand', encodePowerShell(WINDOWS_SCRIPT)],
      env: { ...process.env, INVOICE_PICK_DIR: initialDir, INVOICE_PICK_TITLE: title },
    };
  }

  if (platform === 'darwin') {
    const script = [
      'on run argv',
      'set startPath to item 1 of argv',
      'set promptText to item 2 of argv',
      'if startPath is "" then',
      'POSIX path of (choose folder with prompt promptText)',
      'else',
      'POSIX path of (choose folder with prompt promptText default location POSIX file startPath)',
      'end if',
      'end run',
    ];
    const args = [];
    for (const line of script) args.push('-e', line);
    args.push(initialDir || '', title);
    return { command: 'osascript', args, env: process.env };
  }

  if (platform !== 'linux' && platform !== 'freebsd' && platform !== 'openbsd') {
    throw new AppError('当前系统不支持目录选择对话框，请手动输入路径。');
  }

  const zenity = findCommand('zenity');
  if (zenity) {
    const args = ['--file-selection', '--directory', `--title=${title}`];
    if (initialDir) args.push(`--filename=${withTrailingSeparator(initialDir)}`);
    return { command: zenity, args, env: process.env };
  }

  const kdialog = findCommand('kdialog');
  if (kdialog) {
    return {
      command: kdialog,
      args: ['--title', title, '--getexistingdirectory', initialDir || process.env.HOME || ''],
      env: process.env,
    };
  }

  const yad = findCommand('yad');
  if (yad) {
    const args = ['--file', '--directory', `--title=${title}`];
    if (initialDir) args.push(`--filename=${withTrailingSeparator(initialDir)}`);
    return { command: yad, args, env: process.env };
  }

  throw new AppError('当前系统没有可用的目录选择对话框（未找到 zenity/kdialog/yad），请手动输入路径。');
}

function run(command, args, env) {
  return new Promise((resolve, reject) => {
    let child;
    try {
      child = spawn(command, args, { env, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
    } catch (err) {
      reject(err);
      return;
    }

    let stdout = '';
    let stderr = '';
    let settled = false;
    const finish = (fn, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      fn(value);
    };
    const timer = setTimeout(() => {
      child.kill();
      finish(reject, new AppError('目录选择超时，请重试或手动输入路径。'));
    }, PICK_TIMEOUT_MS);

    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (chunk) => {
      stdout += chunk;
    });
    child.stderr.on('data', (chunk) => {
      stderr += chunk;
    });
    child.on('error', (err) => {
      finish(reject, new AppError(`无法打开目录选择对话框：${err.message}`));
    });
    child.on('close', (code) => {
      finish(resolve, { code, stdout, stderr });
    });
  });
}

function cleanSelectedPath(value) {
  const selected = String(value || '').replace(/\r?\n$/, '').trim();
  if (!selected) return null;
  // macOS 的 POSIX path 带结尾斜杠（根目录 / 除外）。
  const trimmed = selected.replace(/\/+$/, '');
  return trimmed || '/';
}

/**
 * 弹出本机系统的目录选择对话框，返回绝对路径；用户取消时返回 null。
 * 只应在服务端（本机）调用。
 */
export async function pickDirectory({ initialDir = '', title = DEFAULT_TITLE } = {}) {
  const plan = buildPickerCommand(process.platform, { initialDir, title });
  const { code, stdout, stderr } = await run(plan.command, plan.args, plan.env);
  const errorText = stderr.trim();

  if (process.platform === 'win32') {
    if (code !== 0) throw new AppError(`目录选择对话框打开失败：${errorText || `退出码 ${code}`}`);
    if (!stdout.trim()) return null;
    try {
      return cleanSelectedPath(Buffer.from(stdout.trim(), 'base64').toString('utf8'));
    } catch {
      throw new AppError('目录选择结果无法解析，请手动输入路径。');
    }
  }

  if (process.platform === 'darwin') {
    if (code === 0) return cleanSelectedPath(stdout);
    if (/user canceled|\(-128\)/i.test(errorText)) return null;
    throw new AppError(`目录选择对话框打开失败：${errorText || `退出码 ${code}`}`);
  }

  // Linux / BSD：zenity、kdialog、yad 选中时退出码 0，取消时 1。
  if (code === 0) return cleanSelectedPath(stdout);
  if (code === 1 && !errorText) return null;
  if (/cannot open display|no display|could not connect to display/i.test(errorText)) {
    throw new AppError('无法打开目录选择对话框：当前没有可用的图形桌面环境，请手动输入路径。');
  }
  throw new AppError(`目录选择对话框打开失败：${errorText || `退出码 ${code}`}`);
}
