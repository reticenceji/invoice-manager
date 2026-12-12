//! 金额（分）→ 人民币大写（壹贰叁肆伍陆柒捌玖拾佰仟）。
//! 用于报销汇总的合计金额，如 73698 分 → 柒佰叁拾陆元玖角捌分。
//! 对应 Node 版 `src/chinese-amount.mjs`。
//!
//! 测试里的数字按“元_角分”分组书写（如 `736_98` 表示 736.98 元）。
const DIGITS: [&str; 10] = ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"];
const UNITS: [&str; 4] = ["", "拾", "佰", "仟"];
const SECTIONS: [&str; 3] = ["", "万", "亿"];

/// 0-9999 的整数段转大写，段内补零；如 1002 → 壹仟零贰。
fn section_to_chinese(section: u64) -> String {
    let text = section.to_string();
    let length = text.len();
    let mut str = String::new();
    let mut zero_pending = false;
    for (i, ch) in text.char_indices() {
        let digit = ch.to_digit(10).unwrap_or(0);
        if digit == 0 {
            zero_pending = true;
            continue;
        }
        if zero_pending && !str.is_empty() {
            str.push('零');
        }
        str.push_str(DIGITS[digit as usize]);
        str.push_str(UNITS[length - 1 - i]);
        zero_pending = false;
    }
    str
}

/// 整数部分转大写（万元进位分段）；0 返回空串（由调用方决定是否输出“元”）。
fn integer_to_chinese(value: u64) -> String {
    if value == 0 {
        return String::new();
    }
    let mut sections = Vec::new();
    let mut rest = value;
    while rest > 0 {
        sections.push(rest % 10000);
        rest /= 10000;
    }

    let mut result = String::new();
    for i in (0..sections.len()).rev() {
        let section = sections[i];
        if section == 0 {
            continue;
        }
        let mut piece = section_to_chinese(section);
        if !result.is_empty() {
            // 跨段补零：相邻高位段的个位（即万位/亿位）为 0，或本段千位为 0（不足千）。
            let boundary_zero = i + 1 < sections.len() && sections[i + 1] % 10 == 0;
            if boundary_zero || section < 1000 {
                piece = format!("零{piece}");
            }
        }
        result.push_str(&piece);
        result.push_str(SECTIONS.get(i).copied().unwrap_or(""));
    }
    result
}

/**
 * 分 → 人民币大写。
 * 规则：角分都为 0 结尾“整”；分不为 0 时逐位写出（角为 0 补“零”）；
 * 金额为 0 时输出“零元整”。仅支持非负整数分。
 */
pub fn amount_to_chinese_words(cents: i64) -> String {
    if cents < 0 {
        return String::new();
    }
    let cents = cents as u64;
    if cents == 0 {
        return "零元整".to_string();
    }

    let yuan = cents / 100;
    let jiao = (cents / 10) % 10;
    let fen = cents % 10;

    let mut result = integer_to_chinese(yuan);
    if !result.is_empty() {
        result.push('元');
    } else if jiao == 0 && fen == 0 {
        result = "零元".to_string();
    }

    if jiao == 0 && fen == 0 {
        result.push('整');
        return result;
    }
    if jiao > 0 {
        result.push_str(DIGITS[jiao as usize]);
        result.push('角');
    } else if yuan > 0 {
        // 角位为 0 而分位不为 0：补“零”，如 100.05 → 壹佰元零伍分。
        result.push('零');
    }
    if fen > 0 {
        result.push_str(DIGITS[fen as usize]);
        result.push('分');
    } else {
        // 有角无分：结尾“整”。
        result.push('整');
    }
    result
}

#[cfg(test)]
#[allow(clippy::inconsistent_digit_grouping)]
mod tests {
    use super::amount_to_chinese_words as words;

    #[test]
    fn documented_examples() {
        assert_eq!(words(736_98), "柒佰叁拾陆元玖角捌分");
        assert_eq!(words(10_005), "壹佰元零伍分");
        assert_eq!(words(0), "零元整");
    }

    #[test]
    fn zero_and_whole_yuan_end_with_zheng() {
        assert_eq!(words(100_00), "壹佰元整");
        assert_eq!(words(10_50), "壹拾元伍角整");
        assert_eq!(words(10_05), "壹拾元零伍分");
        assert_eq!(words(5), "伍分");
        assert_eq!(words(50), "伍角整");
    }

    #[test]
    fn section_zeros() {
        assert_eq!(words(100_200, ), "壹仟零贰元整");
        assert_eq!(words(10_020_000), "壹拾万零贰佰元整");
        // 1,000,200 元：万位为 0，跨段补“零”。
        assert_eq!(words(100_020_000), "壹佰万零贰佰元整");
        // 100,020,000 元（一亿零二万）：中间一段整段为 0 时跳过。
        assert_eq!(words(10_002_000_000), "壹亿零贰万元整");
        assert_eq!(words(120_000_000), "壹佰贰拾万元整");
        // 有角无分：结尾“整”。
        assert_eq!(words(1_234_567_890), "壹仟贰佰叁拾肆万伍仟陆佰柒拾捌元玖角整");
    }

    #[test]
    fn negative_is_empty() {
        assert_eq!(words(-1), "");
    }
}
