//! 与 Node 版行为对齐的小工具：JS 的字符串转换、空白处理、数字解析等。
//!
//! 这些函数看起来“多余”，但旧版是 JavaScript，校验与清洗规则都建立在 JS 的语义上
//! （例如 `String(value)`、`trim()`、`Number(value)`、按 UTF-16 码元计的 `length`）。
//! 为了让“同样的输入得到同样的结果”，这里逐条复刻，而不是换成 Rust 的近似写法。

use serde_json::Value;

/// JS `String.prototype.trim` / 正则 `\s` 认定的空白（WhiteSpace + LineTerminator，含 BOM）。
pub fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}' | '\u{000A}' | '\u{000B}' | '\u{000C}' | '\u{000D}' | '\u{0020}' | '\u{00A0}'
            | '\u{1680}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    ) || ('\u{2000}'..='\u{200A}').contains(&c)
}

/// 等价于 JS 的 `str.trim()`。
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// JS 字符串的 `length`（UTF-16 码元数；emoji 等增补平面字符算 2）。
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// JS 的 `str.slice(start, end)`（按 UTF-16 码元切分）。
/// 切到代理对中间时 JS 会留下孤立的代理项，写入文件/数据库时变成替换字符，这里直接给出同样的结果。
pub fn utf16_slice(text: &str, start: usize, end: usize) -> String {
    let units: Vec<u16> = text
        .encode_utf16()
        .enumerate()
        .filter(|(index, _)| *index >= start && *index < end)
        .map(|(_, unit)| unit)
        .collect();
    String::from_utf16_lossy(&units)
}

/// JS 的 `String(value)`。
pub fn js_to_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_to_js_string(n),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| if item.is_null() { String::new() } else { js_to_string(item) })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn number_to_js_string(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    match n.as_f64() {
        // JS 对整数值的浮点数不输出 “.0”。
        Some(f) if f.is_finite() && f == f.trunc() && f.abs() < 1e21 => {
            format!("{}", f.trunc() as i128)
        }
        Some(f) => format!("{f}"),
        None => String::new(),
    }
}

/// JS 的真假值判断（`if (value)`）。
pub fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// JS 的 `Number(value)`；无法解析时为 NaN（`undefined`/缺失即 NaN）。
pub fn js_number(text: Option<&str>) -> f64 {
    let Some(text) = text else { return f64::NAN };
    let trimmed = js_trim(text);
    if trimmed.is_empty() {
        return 0.0;
    }
    match trimmed {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    trimmed.parse::<f64>().unwrap_or(f64::NAN)
}

/// JS 的 `Number(value)` 作用于任意 JSON 值：`Number(null)` 是 0，布尔是 1/0，数组先转字符串。
pub fn js_to_number(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        Value::Null => 0.0,
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::String(text) => js_number(Some(text)),
        Value::Array(items) => {
            if items.is_empty() {
                0.0
            } else {
                js_number(Some(&js_to_string(value)))
            }
        }
        Value::Object(_) => f64::NAN,
    }
}

/// `value ?? fallback`：null / undefined（缺失）时取 fallback。
pub fn nullish<'a>(value: Option<&'a Value>, fallback: &'a Value) -> &'a Value {
    match value {
        None | Some(Value::Null) => fallback,
        Some(v) => v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trim_follows_js_whitespace() {
        assert_eq!(js_trim("\u{3000}\u{FEFF} a\u{00A0}\n"), "a");
        assert_eq!(js_trim("  "), "");
    }

    #[test]
    fn string_conversion_matches_js() {
        assert_eq!(js_to_string(&json!(null)), "null");
        assert_eq!(js_to_string(&json!(1.0)), "1");
        assert_eq!(js_to_string(&json!(1.5)), "1.5");
        assert_eq!(js_to_string(&json!(-12)), "-12");
        assert_eq!(js_to_string(&json!(true)), "true");
        assert_eq!(js_to_string(&json!(["a", null, 2])), "a,,2");
        assert_eq!(js_to_string(&json!({"a": 1})), "[object Object]");
    }

    #[test]
    fn number_parsing_matches_js() {
        assert!(js_number(None).is_nan());
        assert!(js_number(Some("abc")).is_nan());
        assert_eq!(js_number(Some(" 12.7 ")), 12.7);
        assert_eq!(js_number(Some("")), 0.0);
        assert_eq!(js_number(Some("-3")), -3.0);
    }

    #[test]
    fn number_coercion_matches_js() {
        assert_eq!(js_to_number(&json!(null)), 0.0);
        assert_eq!(js_to_number(&json!(true)), 1.0);
        assert_eq!(js_to_number(&json!(false)), 0.0);
        assert_eq!(js_to_number(&json!(" 12.5 ")), 12.5);
        assert_eq!(js_to_number(&json!("")), 0.0);
        assert_eq!(js_to_number(&json!([])), 0.0);
        assert_eq!(js_to_number(&json!([7])), 7.0);
        assert!(js_to_number(&json!({})).is_nan());
        assert!(js_to_number(&json!("abc")).is_nan());
    }

    #[test]
    fn utf16_helpers() {
        assert_eq!(utf16_len("发票"), 2);
        assert_eq!(utf16_len("a😀"), 3);
        assert_eq!(utf16_slice("a😀b", 0, 3), "a😀");
        assert_eq!(utf16_slice("a😀b", 0, 2), "a\u{FFFD}");
        assert_eq!(utf16_slice("abcdef", 2, 4), "cd");
    }

    #[test]
    fn truthiness() {
        assert!(!js_truthy(&json!(null)));
        assert!(!js_truthy(&json!(0)));
        assert!(!js_truthy(&json!("")));
        assert!(js_truthy(&json!("0")));
        assert!(js_truthy(&json!([])));
    }
}
