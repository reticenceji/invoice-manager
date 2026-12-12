//! 概览统计（dashboard / mapDeadlineRow）。对应 Node 版 `src/repo.mjs` 第 1122–1236 行。
//!
//! 与 1.x 的有意差别：概览的“待报销金额”和“本月支出”会计入项目的餐饮补助
//!（1.x 只汇总条目金额，把餐补漏掉了）。规则见 `PENDING_MEAL_PROJECTS_SQL` 与
//! `meal_cents_in_month`，用例在 tests/repo_search_dashboard.rs。

use std::collections::HashMap;

use chrono::NaiveDate;

use super::*;

use crate::config::{local_date_string, local_date_string_days_from_now, local_month_string};
use crate::repo::search::missing_requirement_exists_sql;

/// 餐补是否算作“待报销”，跟着项目走：项目里还有“待报销”状态的条目时算；
/// 或者是没有登记任何条目的进行中项目（这时项目列表里的总金额也只有餐补，保持一致）。
const PENDING_MEAL_PROJECTS_SQL: &str = "
  SELECT p.start_date, p.end_date, p.meal_days
  FROM projects p
  WHERE EXISTS (SELECT 1 FROM items i WHERE i.project_id = p.id AND i.reimburse_status = 'pending')
     OR (p.status = 'active' AND NOT EXISTS (SELECT 1 FROM items i WHERE i.project_id = p.id))
";

/// 项目的餐补里属于 `month`（YYYY-MM）的那一部分。
///
/// 餐补本身没有发生日期，按出差日期落在该月的天数占出差总天数的比例分摊：
/// `餐补 × 当月内的出差天数 ÷ 出差总天数`（四舍五入到分）。
/// 出差天数与 `trip_days` 的口径一致：含首尾，没有结束日期（或结束早于开始）按 1 天计。
pub fn meal_cents_in_month(
    start_date: &str,
    end_date: Option<&str>,
    custom_meal_days: Option<i64>,
    meal_rate_cents: i64,
    month: &str,
) -> i64 {
    let trip = trip_days(start_date, end_date);
    let (_, _, meal_cents) = meal_allowance(start_date, end_date, custom_meal_days, meal_rate_cents);
    if meal_cents == 0 {
        return 0;
    }
    let Ok(mut day) = NaiveDate::parse_from_str(start_date, "%Y-%m-%d") else {
        return 0;
    };
    let mut days_in_month = 0i64;
    for _ in 0..trip {
        if day.format("%Y-%m").to_string() == month {
            days_in_month += 1;
        }
        day += chrono::Duration::days(1);
    }
    if days_in_month == 0 {
        return 0;
    }
    if days_in_month >= trip {
        return meal_cents;
    }
    // 四舍五入：先加上半个单位再整除，避免浮点误差。
    (meal_cents * days_in_month + trip / 2) / trip
}

/// 对应 `mapDeadlineRow(row)`。
fn map_deadline_row(row: &Row) -> Value {
    json!({
        "itemId": text(row, "item_id"),
        "projectId": text(row, "project_id"),
        "projectName": text(row, "project_name"),
        "title": text(row, "title"),
        "expenseDate": text(row, "expense_date"),
        "amountCents": opt(row, "amount_cents"),
        "deadline": opt(row, "deadline"),
        "reimburseStatus": text(row, "reimburse_status"),
    })
}

impl Repo {
    /// 对应 `dashboard()`。
    pub fn dashboard(&self) -> AppResult<Value> {
        let today = local_date_string(None);
        let month = local_month_string(None);
        let in_seven_days = local_date_string_days_from_now(7);

        let pending = query_row(
            self.conn(),
            "SELECT COUNT(*) AS n, COALESCE(SUM(amount_cents), 0) AS v FROM items WHERE reimburse_status = 'pending'",
            [],
        )?;
        let active_projects = query_row(
            self.conn(),
            "SELECT COUNT(*) AS n FROM projects WHERE status = 'active'",
            [],
        )?;
        let month_spent = query_row(
            self.conn(),
            "SELECT COALESCE(SUM(amount_cents), 0) AS v FROM items WHERE substr(expense_date, 1, 7) = ?",
            [&month],
        )?;

        // 餐饮补助没有自己的报销状态，也没有发生日期：算作待报销的部分跟着项目走，
        // 本月支出里的部分按出差日期落在当月的天数分摊。
        let meal_rate = self.read_meal_rate_cents();
        let meal_of = |row: &Row| {
            meal_allowance(
                text(row, "start_date"),
                opt_text(row, "end_date").as_deref(),
                opt_int(row, "meal_days"),
                meal_rate,
            )
        };
        let pending_meal_cents: i64 = query_rows(self.conn(), PENDING_MEAL_PROJECTS_SQL, [])?
            .iter()
            .map(|row| meal_of(row).2)
            .sum();
        let month_meal_cents: i64 = query_rows(
            self.conn(),
            "SELECT start_date, end_date, meal_days FROM projects",
            [],
        )?
        .iter()
        .map(|row| {
            meal_cents_in_month(
                text(row, "start_date"),
                opt_text(row, "end_date").as_deref(),
                opt_int(row, "meal_days"),
                meal_rate,
                &month,
            )
        })
        .sum();
        let pending_items_cents = pending.as_ref().map(|r| int(r, "v")).unwrap_or(0);
        let month_items_cents = month_spent.as_ref().map(|r| int(r, "v")).unwrap_or(0);
        let missing_exists = missing_requirement_exists_sql("i.id");
        let missing_items_sql = format!("SELECT COUNT(*) AS n FROM items i WHERE {missing_exists}");
        let missing_items = query_row(self.conn(), &missing_items_sql, [])?;

        let missing_rows_sql = format!(
            "SELECT i.id AS item_id, i.title, i.expense_date, i.amount_cents, p.id AS project_id, p.name AS project_name,
                (SELECT group_concat(ct.name, '、') FROM item_requirements r
                   JOIN credential_types ct ON ct.id = r.credential_type_id
                   WHERE r.item_id = i.id AND r.required = 1 AND r.satisfied_manual = 0
                     AND NOT EXISTS (
                       SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
                     )) AS missing_names
         FROM items i JOIN projects p ON p.id = i.project_id
         WHERE {missing_exists}
         ORDER BY p.start_date DESC, i.expense_date ASC
         LIMIT 200"
        );
        let missing_rows = query_rows(self.conn(), &missing_rows_sql, [])?;

        // 用 Vec + 索引表保持项目首次出现的顺序，与 JS 的 Map 插入顺序一致。
        let mut group_index: HashMap<String, usize> = HashMap::new();
        let mut missing_groups: Vec<Value> = Vec::new();
        for row in &missing_rows {
            let project_id = text(row, "project_id").to_string();
            let missing_names: Vec<Value> = opt_text(row, "missing_names")
                .filter(|names| !names.is_empty())
                .map(|names| {
                    names
                        .split('、')
                        .map(|name| Value::String(name.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let item = json!({
                "itemId": text(row, "item_id"),
                "title": text(row, "title"),
                "expenseDate": text(row, "expense_date"),
                "amountCents": opt(row, "amount_cents"),
                "missingNames": missing_names,
            });
            if let Some(&idx) = group_index.get(&project_id) {
                missing_groups[idx]["items"]
                    .as_array_mut()
                    .expect("group.items 是数组")
                    .push(item);
            } else {
                let idx = missing_groups.len();
                group_index.insert(project_id.clone(), idx);
                missing_groups.push(json!({
                    "projectId": project_id,
                    "projectName": text(row, "project_name"),
                    "items": [item],
                }));
            }
        }

        let deadline_select = "
      SELECT i.id AS item_id, i.title, i.expense_date, i.amount_cents, i.deadline, i.reimburse_status,
             p.id AS project_id, p.name AS project_name
      FROM items i JOIN projects p ON p.id = i.project_id
    ";
        let overdue_sql = format!(
            "{deadline_select}
         WHERE i.reimburse_status != 'reimbursed' AND i.deadline IS NOT NULL AND i.deadline < ?
         ORDER BY i.deadline ASC LIMIT 50"
        );
        let overdue: Vec<Value> = query_rows(self.conn(), &overdue_sql, [&today])?
            .iter()
            .map(map_deadline_row)
            .collect();

        let upcoming_sql = format!(
            "{deadline_select}
         WHERE i.reimburse_status != 'reimbursed' AND i.deadline IS NOT NULL
           AND i.deadline >= ? AND i.deadline <= ?
         ORDER BY i.deadline ASC LIMIT 50"
        );
        let upcoming: Vec<Value> = query_rows(self.conn(), &upcoming_sql, [&today, &in_seven_days])?
            .iter()
            .map(map_deadline_row)
            .collect();

        let recent_sql = "SELECT i.id AS item_id, i.title, i.expense_date, i.amount_cents, i.deadline, i.reimburse_status,
                p.id AS project_id, p.name AS project_name
         FROM items i JOIN projects p ON p.id = i.project_id
         ORDER BY i.created_at DESC LIMIT 8";
        let recent: Vec<Value> = query_rows(self.conn(), recent_sql, [])?
            .iter()
            .map(map_deadline_row)
            .collect();

        Ok(json!({
            "summary": {
                // pendingCount 只数条目；pendingAmountCents 另外计入待报销的餐饮补助（见 pendingMealCents）。
                "pendingCount": pending.as_ref().map(|r| int(r, "n")).unwrap_or(0),
                "pendingAmountCents": pending_items_cents + pending_meal_cents,
                "pendingMealCents": pending_meal_cents,
                "activeProjects": active_projects.as_ref().map(|r| int(r, "n")).unwrap_or(0),
                "missingItems": missing_items.as_ref().map(|r| int(r, "n")).unwrap_or(0),
                // monthSpentCents = 本月发生日期的条目金额 + 餐补里属于本月的部分（见 monthMealCents）。
                "monthSpentCents": month_items_cents + month_meal_cents,
                "monthMealCents": month_meal_cents,
                "month": month,
            },
            "missingGroups": missing_groups,
            "overdue": overdue,
            "upcoming": upcoming,
            "recent": recent,
        }))
    }
}
