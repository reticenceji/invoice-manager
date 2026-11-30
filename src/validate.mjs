import { badRequest } from './errors.mjs';

const DATE_RE = /^(\d{4})-(\d{2})-(\d{2})$/;

export function requiredText(value, label, max = 200) {
  const text = typeof value === 'string' ? value.trim() : '';
  if (!text) throw badRequest(`${label}不能为空`);
  if (text.length > max) throw badRequest(`${label}不能超过 ${max} 个字符`);
  return text;
}

export function optionalText(value, label, max = 2000) {
  if (value === undefined || value === null) return '';
  const text = String(value).trim();
  if (text.length > max) throw badRequest(`${label}不能超过 ${max} 个字符`);
  return text;
}

/** 校验并返回 YYYY-MM-DD；required=false 时允许空值返回 null。 */
export function parseDateValue(value, label, { required = false } = {}) {
  if (value === undefined || value === null || value === '') {
    if (required) throw badRequest(`${label}不能为空`);
    return null;
  }
  const text = String(value).trim();
  const match = DATE_RE.exec(text);
  if (!match) throw badRequest(`${label}格式应为 YYYY-MM-DD`);
  const [y, m, d] = [Number(match[1]), Number(match[2]), Number(match[3])];
  const date = new Date(Date.UTC(y, m - 1, d));
  if (
    date.getUTCFullYear() !== y ||
    date.getUTCMonth() !== m - 1 ||
    date.getUTCDate() !== d ||
    y < 1900 ||
    y > 2200
  ) {
    throw badRequest(`${label}不是有效日期`);
  }
  return text;
}

/** "1,234.5" / 1234.5 / "" → 分为单位的整数；空值返回 null。 */
export function parseAmountToCents(value, label = '金额') {
  if (value === undefined || value === null || value === '') return null;
  let raw = typeof value === 'number' ? String(value) : String(value).trim();
  raw = raw.replace(/[¥￥\s,，]/g, '');
  if (raw === '') return null;
  if (!/^\d{1,7}(\.\d{1,2})?$/.test(raw)) {
    throw badRequest(`${label}格式不正确，最多两位小数且不超过 9,999,999.99`);
  }
  const cents = Math.round(Number(raw) * 100);
  if (!Number.isSafeInteger(cents) || cents > 999999999) {
    throw badRequest(`${label}超出可记录范围`);
  }
  return cents;
}

export function oneOf(value, allowed, label, fallback) {
  if (value === undefined || value === null || value === '') {
    if (fallback !== undefined) return fallback;
    throw badRequest(`${label}不能为空`);
  }
  if (!allowed.includes(value)) throw badRequest(`${label}取值不合法`);
  return value;
}

export function parseBooleanFlag(value, fallback = true) {
  if (value === undefined || value === null) return fallback;
  return value === true || value === 1 || value === '1' || value === 'true';
}

const UNSAFE_FILENAME_CHARS = /[<>:"/\\|?*\u0000-\u001f\u007f]/g;

/** 去掉路径与非法字符，限制长度，保留扩展名。 */
export function normalizeFilename(name, fallback = '附件') {
  let text = typeof name === 'string' ? name : '';
  text = text.replace(UNSAFE_FILENAME_CHARS, '_').replace(/\s+/g, ' ');
  text = text.replace(/^[.\s]+|[.\s]+$/g, '');
  if (!text) return fallback;
  if (text.length > 180) {
    const dot = text.lastIndexOf('.');
    const ext = dot > 0 && text.length - dot <= 12 ? text.slice(dot) : '';
    text = text.slice(0, 180 - ext.length) + ext;
  }
  return text;
}

export function parseLimit(value, { max = 500, fallback = 100 } = {}) {
  const n = Number(value);
  if (!Number.isFinite(n)) return fallback;
  const int = Math.trunc(n);
  if (int <= 0) return fallback;
  return Math.min(int, max);
}

export function parseOffset(value) {
  const n = Number(value);
  if (!Number.isFinite(n) || n < 0) return 0;
  return Math.trunc(n);
}

export function idOrNull(value) {
  if (value === undefined || value === null || value === '') return null;
  return String(value);
}
