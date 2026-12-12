//! 日期/金额/文件名等校验。对应 Node 版 `src/validate.mjs`，错误文案逐条保持一致。
//!
//! 入参沿用 JSON（`serde_json::Value`），语义与 JS 版对齐，例如“非字符串按空值处理”。

use chrono::NaiveDate;
use serde_json::Value;

use crate::error::{bad_request, AppResult};
use crate::jscompat::{is_js_whitespace, js_to_string, js_trim, utf16_len, utf16_slice};

pub fn required_text(value: &Value, label: &str, max: usize) -> AppResult<String> {
    let text = match value {
        Value::String(s) => js_trim(s),
        _ => "",
    };
    if text.is_empty() {
        return Err(bad_request(format!("{label}不能为空")));
    }
    if utf16_len(text) > max {
        return Err(bad_request(format!("{label}不能超过 {max} 个字符")));
    }
    Ok(text.to_string())
}

pub fn optional_text(value: &Value, label: &str, max: usize) -> AppResult<String> {
    if value.is_null() {
        return Ok(String::new());
    }
    let converted = js_to_string(value);
    let text = js_trim(&converted);
    if utf16_len(text) > max {
        return Err(bad_request(format!("{label}不能超过 {max} 个字符")));
    }
    Ok(text.to_string())
}

/// 校验并返回 YYYY-MM-DD；`required = false` 时允许空值（null / 空字符串）返回 None。
pub fn parse_date_value(value: &Value, label: &str, required: bool) -> AppResult<Option<String>> {
    if value.is_null() || value.as_str() == Some("") {
        if required {
            return Err(bad_request(format!("{label}不能为空")));
        }
        return Ok(None);
    }
    let converted = js_to_string(value);
    let text = js_trim(&converted);
    // 与 JS 版一样分两步报错：先看外形，再看是不是真实存在的日期。
    if !is_iso_date_format(text) {
        return Err(bad_request(format!("{label}格式应为 YYYY-MM-DD")));
    }
    if !is_real_date(text) {
        return Err(bad_request(format!("{label}不是有效日期")));
    }
    Ok(Some(text.to_string()))
}

/// `^\d{4}-\d{2}-\d{2}$`：只看外形。
fn is_iso_date_format(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes.iter().enumerate().all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

/// 1900-2200 年间真实存在的日历日期（JS 版用 `Date.UTC` 往返比较 + 年份范围）。
fn is_real_date(text: &str) -> bool {
    // 调用前已确认 10 个字节都是 ASCII，按字节切片是安全的。
    let year: i32 = text[0..4].parse().unwrap_or(0);
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..10].parse().unwrap_or(0);
    (1900..=2200).contains(&year) && NaiveDate::from_ymd_opt(year, month, day).is_some()
}

/// "1,234.5" / 1234.5 / "" → 分为单位的整数；空值返回 None。
pub fn parse_amount_to_cents(value: &Value, label: &str) -> AppResult<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    // JS：数字不 trim，其余类型转字符串后 trim。
    let mut raw = match value {
        Value::Number(_) => js_to_string(value),
        other => js_trim(&js_to_string(other)).to_string(),
    };
    raw.retain(|c| !matches!(c, '¥' | '￥' | ',' | '，') && !is_js_whitespace(c));
    if raw.is_empty() {
        return Ok(None);
    }

    // ^\d{1,7}(\.\d{1,2})?$（在第一个小数点处切分，第二个小数点会留在小数部分里导致不合法）
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (integer, fraction) = match raw.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (raw.as_str(), None),
    };
    let valid = digits(integer)
        && integer.len() <= 7
        && match fraction {
            None => true,
            Some(fraction) => digits(fraction) && fraction.len() <= 2,
        };
    if !valid {
        return Err(bad_request(format!(
            "{label}格式不正确，最多两位小数且不超过 9,999,999.99"
        )));
    }

    // 等价于 Math.round(Number(raw) * 100)：最多两位小数，直接按十进制换算。
    let fraction = fraction.unwrap_or("");
    let whole: i64 = integer.parse().unwrap_or(0);
    let mut cents = whole * 100;
    for (index, ch) in fraction.chars().enumerate() {
        cents += ch.to_digit(10).unwrap_or(0) as i64 * if index == 0 { 10 } else { 1 };
    }
    if cents > 999_999_999 {
        return Err(bad_request(format!("{label}超出可记录范围")));
    }
    Ok(Some(cents))
}

/// 取值必须是 `allowed` 之一；空值时取 `fallback`（没有则报错）。
pub fn one_of(value: &Value, allowed: &[&str], label: &str, fallback: Option<&str>) -> AppResult<String> {
    let empty = match value {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        _ => false,
    };
    if empty {
        return match fallback {
            Some(fb) => Ok(fb.to_string()),
            None => Err(bad_request(format!("{label}不能为空"))),
        };
    }
    match value {
        Value::String(s) if allowed.contains(&s.as_str()) => Ok(s.clone()),
        _ => Err(bad_request(format!("{label}取值不合法"))),
    }
}

pub fn parse_boolean_flag(value: &Value, fallback: bool) -> bool {
    if value.is_null() {
        return fallback;
    }
    matches!(value, Value::Bool(true))
        || value.as_i64() == Some(1)
        || value.as_str() == Some("1")
        || value.as_str() == Some("true")
}

/// 去掉路径与非法字符，限制长度，保留扩展名。
pub fn normalize_filename(name: &Value, fallback: &str) -> String {
    let mut text: String = match name {
        Value::String(s) => s.chars().map(unsafe_char).collect(),
        _ => String::new(),
    };

    // `\s+` → 单个空格；开头的空白直接去掉（等价于之后的 `^[.\s]+` 清理）。
    let mut collapsed = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if is_js_whitespace(ch) {
            pending_space = !collapsed.is_empty();
            continue;
        }
        if pending_space {
            collapsed.push(' ');
            pending_space = false;
        }
        collapsed.push(ch);
    }
    text = collapsed;
    // `^[.\s]+|[.\s]+$` → ''
    text = text
        .trim_matches(|c: char| c == '.' || is_js_whitespace(c))
        .to_string();

    if text.is_empty() {
        return fallback.to_string();
    }
    let length = utf16_len(&text);
    if length > 180 {
        // 保留不超过 12 个字符的扩展名。
        let dot = text.rfind('.').map(|i| utf16_len(&text[..i]));
        let (start, ext) = match dot {
            Some(dot) if dot > 0 && length - dot <= 12 => (180 - (length - dot), &text[text.rfind('.').unwrap()..]),
            _ => (180, ""),
        };
        text = format!("{}{}", utf16_slice(&text, 0, start), ext);
    }
    text
}

/// UNSAFE_FILENAME_CHARS = /[<>:"/\\|?*\u0000-\u001f\u007f]/ → '_'
fn unsafe_char(c: char) -> char {
    if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ('\u{0000}'..='\u{001f}').contains(&c) || c == '\u{007f}' {
        '_'
    } else {
        c
    }
}

pub fn parse_limit(value: Option<&str>, max: i64, fallback: i64) -> i64 {
    let n = crate::jscompat::js_number(value);
    if !n.is_finite() {
        return fallback;
    }
    let int = n.trunc() as i64;
    if int <= 0 {
        return fallback;
    }
    int.min(max)
}

pub fn parse_offset(value: Option<&str>) -> i64 {
    let n = crate::jscompat::js_number(value);
    if !n.is_finite() || n < 0.0 {
        return 0;
    }
    n.trunc() as i64
}

pub fn id_or_null(value: &Value) -> Option<String> {
    if value.is_null() || value.as_str() == Some("") {
        return None;
    }
    Some(js_to_string(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn required_and_optional_text() {
        assert_eq!(required_text(&json!("  发票 "), "名称", 10).unwrap(), "发票");
        let err = required_text(&json!("   "), "名称", 10).unwrap_err();
        assert_eq!(err.message, "名称不能为空");
        assert_eq!(required_text(&json!(123), "名称", 10).unwrap_err().message, "名称不能为空");
        assert_eq!(required_text(&json!("12345"), "名称", 4).unwrap_err().message, "名称不能超过 4 个字符");
        // length 按 UTF-16 码元计：4 个 emoji = 8。
        assert!(required_text(&json!("😀😀😀😀"), "名称", 7).is_err());

        assert_eq!(optional_text(&json!(null), "备注", 10).unwrap(), "");
        assert_eq!(optional_text(&json!(12), "备注", 10).unwrap(), "12");
        assert_eq!(optional_text(&json!(" a "), "备注", 10).unwrap(), "a");
        assert_eq!(optional_text(&json!("abc"), "备注", 2).unwrap_err().message, "备注不能超过 2 个字符");
    }

    #[test]
    fn date_validation() {
        assert_eq!(parse_date_value(&json!("2026-11-29"), "日期", true).unwrap(), Some("2026-11-29".into()));
        assert_eq!(parse_date_value(&json!(null), "日期", false).unwrap(), None);
        assert_eq!(parse_date_value(&json!(""), "日期", false).unwrap(), None);
        assert_eq!(parse_date_value(&json!(null), "日期", true).unwrap_err().message, "日期不能为空");
        // 外形不对 → “格式应为”。
        for bad in ["2026/11/29", "20261129", "2026-1-1", "2026-02-3", "2026-02-30x", "abcd-ef-gh"] {
            assert_eq!(
                parse_date_value(&json!(bad), "日期", true).unwrap_err().message,
                "日期格式应为 YYYY-MM-DD",
                "{bad}"
            );
        }
        // 外形对但不是真实日期 → “不是有效日期”。
        for bad in ["2026-13-01", "2026-00-10", "2026-02-30", "2026-04-31", "2026-11-00", "1899-12-31", "2201-01-01", "0099-01-01"] {
            assert_eq!(
                parse_date_value(&json!(bad), "日期", true).unwrap_err().message,
                "日期不是有效日期",
                "{bad}"
            );
        }
        assert_eq!(parse_date_value(&json!("2024-02-29"), "日期", true).unwrap(), Some("2024-02-29".into()));
    }

    #[test]
    fn amount_parsing() {
        assert_eq!(parse_amount_to_cents(&json!(null), "金额").unwrap(), None);
        assert_eq!(parse_amount_to_cents(&json!(""), "金额").unwrap(), None);
        assert_eq!(parse_amount_to_cents(&json!("￥1,234.5"), "金额").unwrap(), Some(123450));
        assert_eq!(parse_amount_to_cents(&json!(1234.5), "金额").unwrap(), Some(123450));
        assert_eq!(parse_amount_to_cents(&json!(" 7 "), "金额").unwrap(), Some(700));
        assert_eq!(parse_amount_to_cents(&json!("0"), "金额").unwrap(), Some(0));
        assert_eq!(parse_amount_to_cents(&json!("9,999,999.99"), "金额").unwrap(), Some(999_999_999));
        assert_eq!(
            parse_amount_to_cents(&json!("-1"), "金额").unwrap_err().message,
            "金额格式不正确，最多两位小数且不超过 9,999,999.99"
        );
        assert_eq!(parse_amount_to_cents(&json!("1.234"), "金额").unwrap_err().status, 400);
        assert_eq!(parse_amount_to_cents(&json!("10000000"), "金额").unwrap_err().status, 400);
    }

    #[test]
    fn one_of_and_flags() {
        assert_eq!(one_of(&json!(null), &["a", "b"], "状态", Some("a")).unwrap(), "a");
        assert_eq!(one_of(&json!(""), &["a", "b"], "状态", Some("a")).unwrap(), "a");
        assert_eq!(one_of(&json!("b"), &["a", "b"], "状态", None).unwrap(), "b");
        assert_eq!(one_of(&json!(null), &["a"], "状态", None).unwrap_err().message, "状态不能为空");
        assert_eq!(one_of(&json!("c"), &["a"], "状态", None).unwrap_err().message, "状态取值不合法");
        // JS 严格比较：数字 1 不等于字符串 "1"。
        assert!(one_of(&json!(1), &["1"], "状态", None).is_err());

        assert!(parse_boolean_flag(&json!(null), true));
        assert!(!parse_boolean_flag(&json!(null), false));
        assert!(parse_boolean_flag(&json!(1), false));
        assert!(parse_boolean_flag(&json!("1"), false));
        assert!(parse_boolean_flag(&json!("true"), false));
        assert!(parse_boolean_flag(&json!(true), false));
        assert!(!parse_boolean_flag(&json!(0), true));
        assert!(!parse_boolean_flag(&json!("yes"), false));
    }

    #[test]
    fn filename_normalization() {
        assert_eq!(normalize_filename(&json!("a/b:c*d.pdf"), "附件"), "a_b_c_d.pdf");
        assert_eq!(normalize_filename(&json!("  我的   发票 .pdf "), "附件"), "我的 发票 .pdf");
        // 只有开头/结尾的点和空白会被去掉，中间的空格保留。
        assert_eq!(normalize_filename(&json!("我的发票.pdf"), "附件"), "我的发票.pdf");
        assert_eq!(normalize_filename(&json!("..."), "附件"), "附件");
        assert_eq!(normalize_filename(&json!(null), "附件"), "附件");
        assert_eq!(normalize_filename(&json!(123), "附件"), "附件");
        assert_eq!(normalize_filename(&json!(".hidden"), "附件"), "hidden");
        // 制表符属于控制字符，替换为下划线而不是空格。
        assert_eq!(normalize_filename(&json!("a\tb.pdf"), "附件"), "a_b.pdf");

        let long = format!("{}.pdf", "字".repeat(200));
        let shortened = normalize_filename(&json!(long), "附件");
        assert_eq!(shortened.chars().count(), 180);
        assert!(shortened.ends_with(".pdf"));

        // 扩展名取最后一个点之后的部分（.tar.gz 只保留 .gz）。
        let short_ext = format!("{}.tar.gz", "字".repeat(200));
        let shortened = normalize_filename(&json!(short_ext), "附件");
        assert_eq!(shortened.chars().count(), 180);
        assert!(shortened.ends_with(".gz"));

        // 扩展名超过 12 个字符就不保留。
        let long_ext = format!("{}.{}", "字".repeat(200), "e".repeat(13));
        let shortened = normalize_filename(&json!(long_ext), "附件");
        assert_eq!(shortened.chars().count(), 180);
    }

    #[test]
    fn limit_offset_and_id() {
        assert_eq!(parse_limit(None, 500, 100), 100);
        assert_eq!(parse_limit(Some(""), 500, 100), 100);
        assert_eq!(parse_limit(Some("abc"), 500, 100), 100);
        assert_eq!(parse_limit(Some("-3"), 500, 100), 100);
        assert_eq!(parse_limit(Some("12.9"), 500, 100), 12);
        assert_eq!(parse_limit(Some("9999"), 500, 100), 500);

        assert_eq!(parse_offset(None), 0);
        assert_eq!(parse_offset(Some("-5")), 0);
        assert_eq!(parse_offset(Some("40.7")), 40);

        assert_eq!(id_or_null(&json!(null)), None);
        assert_eq!(id_or_null(&json!("")), None);
        assert_eq!(id_or_null(&json!("cat_x")), Some("cat_x".into()));
    }
}
