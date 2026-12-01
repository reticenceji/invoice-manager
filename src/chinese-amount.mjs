/**
 * 金额（分）→ 人民币大写（壹贰叁肆伍陆柒捌玖拾佰仟）。
 * 用于报销汇总的合计金额，如 73698 分 → 柒佰叁拾陆元玖角捌分。
 */
const DIGITS = '零壹贰叁肆伍陆柒捌玖';
const UNITS = ['', '拾', '佰', '仟'];
const SECTIONS = ['', '万', '亿'];

/** 0-9999 的整数段转大写，段内补零；如 1002 → 壹仟零贰。 */
function sectionToChinese(section) {
  const text = String(section);
  const length = text.length;
  let str = '';
  let zeroPending = false;
  for (let i = 0; i < length; i += 1) {
    const digit = Number(text[i]);
    if (digit === 0) {
      zeroPending = true;
      continue;
    }
    if (zeroPending && str) str += '零';
    str += DIGITS[digit] + UNITS[length - 1 - i];
    zeroPending = false;
  }
  return str;
}

/** 整数部分转大写（万元进位分段）；0 返回空串（由调用方决定是否输出“元”）。 */
function integerToChinese(value) {
  if (value === 0) return '';
  const sections = [];
  let rest = value;
  while (rest > 0) {
    sections.push(rest % 10000);
    rest = Math.floor(rest / 10000);
  }

  let result = '';
  for (let i = sections.length - 1; i >= 0; i -= 1) {
    const section = sections[i];
    if (section === 0) continue;
    let piece = sectionToChinese(section);
    if (result) {
      // 跨段补零：相邻高位段的个位（即万位/亿位）为 0，或本段千位为 0（不足千）。
      const boundaryZero = i + 1 < sections.length && sections[i + 1] % 10 === 0;
      if (boundaryZero || section < 1000) piece = `零${piece}`;
    }
    result += piece + SECTIONS[i];
  }
  return result;
}

/**
 * 分 → 人民币大写。
 * 规则：角分都为 0 结尾“整”；分不为 0 时逐位写出（角为 0 补“零”）；
 * 金额为 0 时输出“零元整”。仅支持非负整数分。
 */
export function amountToChineseWords(cents) {
  if (!Number.isInteger(cents) || cents < 0) return '';
  if (cents === 0) return '零元整';

  const yuan = Math.floor(cents / 100);
  const jiao = Math.floor(cents / 10) % 10;
  const fen = cents % 10;

  let result = integerToChinese(yuan);
  if (result) result += '元';
  else if (jiao === 0 && fen === 0) result = '零元';

  if (jiao === 0 && fen === 0) {
    result += '整';
    return result;
  }
  if (jiao > 0) {
    result += DIGITS[jiao] + '角';
  } else if (yuan > 0) {
    // 角位为 0 而分位不为 0：补“零”，如 100.05 → 壹佰元零伍分。
    result += '零';
  }
  if (fen > 0) {
    result += DIGITS[fen] + '分';
  } else {
    // 有角无分：结尾“整”。
    result += '整';
  }
  return result;
}
