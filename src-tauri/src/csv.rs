//! CSV 导出（带 BOM，Excel 可直接打开）。对应 Node 版 `src/csv.mjs`。

use chrono::NaiveDate;
use serde_json::Value;

use crate::config::local_date_string;
use crate::jscompat::js_to_string;

const HEADERS: [&str; 13] = [
    "项目",
    "项目开始",
    "项目结束",
    "条目",
    "类别",
    "发生日期",
    "金额（元）",
    "商户/收款方",
    "发票号",
    "报销状态",
    "凭据进度",
    "缺失凭据",
    "备注",
];

fn escape_cell(text: &str) -> String {
    if text.contains(['"', ',', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// `escapeCell(value)`：null / undefined → ''，其余 `String(value)`。
fn cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(value) => js_to_string(value),
    }
}

/// `${value ?? 0}`：null / undefined → 0。
fn count_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "0".to_string(),
        Some(value) => js_to_string(value),
    }
}

/// `(cents / 100).toFixed(2)`；空值 → ''。
fn yuan_cell(value: Option<&Value>) -> String {
    match value.and_then(|v| v.as_i64()) {
        None => String::new(),
        Some(cents) => format!("{}.{:02}", cents / 100, cents % 100),
    }
}

fn status_label(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(status)) => match status.as_str() {
            "pending" => "待报销".to_string(),
            "submitted" => "已提交".to_string(),
            "reimbursed" => "已报销".to_string(),
            other => other.to_string(),
        },
        Some(other) => js_to_string(other),
    }
}

/// 生成 Excel 可直接打开的 CSV（带 BOM）。`rows` 是 `repo.export_rows()` 的输出。
pub fn build_csv(rows: &[Value]) -> String {
    let mut lines = vec![HEADERS.iter().map(|header| escape_cell(header)).collect::<Vec<_>>().join(",")];
    for row in rows {
        let missing_names = match row.get("missingNames") {
            Some(Value::Array(names)) => names
                .iter()
                .map(|name| if name.is_null() { String::new() } else { js_to_string(name) })
                .collect::<Vec<_>>()
                .join("、"),
            _ => String::new(),
        };
        let cells = [
            cell(row.get("projectName")),
            cell(row.get("projectStartDate")),
            cell(row.get("projectEndDate")),
            cell(row.get("title")),
            cell(row.get("categoryName")),
            cell(row.get("expenseDate")),
            yuan_cell(row.get("amountCents")),
            cell(row.get("payee")),
            cell(row.get("invoiceNo")),
            status_label(row.get("reimburseStatus")),
            format!("{}/{}", count_text(row.get("reqDone")), count_text(row.get("reqRequired"))),
            missing_names,
            cell(row.get("note")),
        ];
        lines.push(cells.iter().map(|text| escape_cell(text)).collect::<Vec<_>>().join(","));
    }
    format!("\u{FEFF}{}\r\n", lines.join("\r\n"))
}

pub fn csv_filename(date: Option<NaiveDate>) -> String {
    format!("发票报销清单-{}.csv", local_date_string(date).replace('-', ""))
}

/// 报销汇总表 CSV：分类 | 单据数量/天数 | 申报金额。`summary` 是 `repo.reimburse_summary()` 的输出。
pub fn build_reimburse_summary_csv(summary: &Value) -> String {
    let mut lines = Vec::new();
    let push = |lines: &mut Vec<String>, cells: [String; 3]| {
        lines.push(cells.iter().map(|text| escape_cell(text)).collect::<Vec<_>>().join(","));
    };

    let total_cents = summary
        .get("total")
        .and_then(|total| total.get("totalCents"))
        .and_then(|value| value.as_i64())
        .unwrap_or(0);
    push(
        &mut lines,
        [
            format!("报销汇总：{}", cell(summary.get("projectName"))),
            String::new(),
            format!("导出日期 {}", local_date_string(None)),
        ],
    );
    push(
        &mut lines,
        ["分类".to_string(), "单据数量/天数".to_string(), "申报金额（元）".to_string()],
    );

    if let Some(Value::Array(rows)) = summary.get("rows") {
        for row in rows {
            let cents = |key: &str| row.get(key).and_then(|v| v.as_i64()).unwrap_or(0);
            let name = if row.get("kind").and_then(|v| v.as_str()) == Some("meal") {
                format!(
                    "{}. {}（{}.{:02} 元/天）",
                    cell(row.get("label")),
                    cell(row.get("name")),
                    cents("mealRateCents") / 100,
                    cents("mealRateCents") % 100
                )
            } else {
                format!("{}. {}", cell(row.get("label")), cell(row.get("name")))
            };
            let quantity = if row.get("countMode").and_then(|v| v.as_str()) == Some("days") {
                format!("{} 天", cell(row.get("nights")))
            } else {
                cell(row.get("itemCount"))
            };
            push(
                &mut lines,
                [name, quantity, format!("{}.{:02}", cents("totalCents") / 100, cents("totalCents") % 100)],
            );
        }
    }

    if let Some(unclassified) = summary.get("unclassified") {
        let item_count = unclassified.get("itemCount").and_then(|v| v.as_i64()).unwrap_or(0);
        let total_cents = unclassified.get("totalCents").and_then(|v| v.as_i64()).unwrap_or(0);
        if item_count > 0 {
            push(
                &mut lines,
                [
                    "未分类".to_string(),
                    item_count.to_string(),
                    format!("{}.{:02}", total_cents / 100, total_cents % 100),
                ],
            );
        }
    }

    push(
        &mut lines,
        [
            "合计".to_string(),
            String::new(),
            format!("{}.{:02}", total_cents / 100, total_cents % 100),
        ],
    );
    push(
        &mut lines,
        [
            "合计金额（大写）".to_string(),
            cell(summary.get("total").and_then(|total| total.get("totalAmountWords"))),
            String::new(),
        ],
    );
    format!("\u{FEFF}{}\r\n", lines.join("\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn csv_has_bom_crlf_and_quotes_cells() {
        let csv = build_csv(&[
            json!({
                "projectName": "杭州,出差", "projectStartDate": "2026-11-10", "projectEndDate": null,
                "title": "打车", "categoryName": "打车", "expenseDate": "2026-11-10",
                "amountCents": 73698, "payee": "滴滴", "invoiceNo": "No.1",
                "reimburseStatus": "pending", "reqDone": 2, "reqRequired": 3,
                "missingNames": ["发票", "行程单"], "note": "含\"引号\"\n换行",
            }),
            json!({ "title": "无金额", "reimburseStatus": "weird", "amountCents": null }),
        ]);
        let text = csv.strip_prefix('\u{FEFF}').unwrap();
        let lines: Vec<&str> = text.trim_end_matches("\r\n").split("\r\n").collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "项目,项目开始,项目结束,条目,类别,发生日期,金额（元）,商户/收款方,发票号,报销状态,凭据进度,缺失凭据,备注");
        assert_eq!(
            lines[1],
            "\"杭州,出差\",2026-11-10,,打车,打车,2026-11-10,736.98,滴滴,No.1,待报销,2/3,发票、行程单,\"含\"\"引号\"\"\n换行\""
        );
        assert_eq!(lines[2], ",,,无金额,,,,,,weird,0/0,,");
        assert!(csv.ends_with("\r\n"));
    }

    #[test]
    fn summary_csv_layout() {
        let summary = json!({
            "projectName": "浙大出差",
            "rows": [
                { "kind": "category", "label": "1", "name": "市内交通费", "countMode": "count", "itemCount": 2, "totalCents": 12345 },
                { "kind": "category", "label": "2", "name": "住宿费", "countMode": "days", "nights": 3, "totalCents": 90000 },
                { "kind": "meal", "label": "3", "name": "餐饮补助", "countMode": "days", "nights": 3, "mealRateCents": 10000, "totalCents": 30000 }
            ],
            "unclassified": { "itemCount": 1, "totalCents": 500 },
            "total": { "totalCents": 132845, "totalAmountWords": "壹仟叁佰贰拾捌元肆角伍分" }
        });
        let csv = build_reimburse_summary_csv(&summary);
        let text = csv.strip_prefix('\u{FEFF}').unwrap();
        let today = local_date_string(None);
        assert_eq!(
            text,
            format!(
                "报销汇总：浙大出差,,导出日期 {today}\r\n分类,单据数量/天数,申报金额（元）\r\n1. 市内交通费,2,123.45\r\n2. 住宿费,3 天,900.00\r\n3. 餐饮补助（100.00 元/天）,3 天,300.00\r\n未分类,1,5.00\r\n合计,,1328.45\r\n合计金额（大写）,壹仟叁佰贰拾捌元肆角伍分,\r\n"
            )
        );
        // 没有未分类条目时不输出该行；合计取 summary.total.totalCents。
        let small = json!({ "projectName": "P", "rows": [], "unclassified": { "itemCount": 0 }, "total": { "totalCents": 50 } });
        assert_eq!(
            build_reimburse_summary_csv(&small),
            format!("\u{FEFF}报销汇总：P,,导出日期 {today}\r\n分类,单据数量/天数,申报金额（元）\r\n合计,,0.50\r\n合计金额（大写）,,\r\n")
        );
    }

    #[test]
    fn filenames_use_local_date() {
        assert_eq!(csv_filename(Some(NaiveDate::from_ymd_opt(2026, 11, 29).unwrap())), "发票报销清单-20261129.csv");
    }
}
