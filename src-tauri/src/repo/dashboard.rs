//! 概览统计（dashboard / mapDeadlineRow）。对应 Node 版 `src/repo.mjs` 第 1122–1236 行。

use std::collections::HashMap;

use super::*;

use crate::config::{local_date_string, local_date_string_days_from_now, local_month_string};
use crate::repo::search::missing_requirement_exists_sql;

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
                "pendingCount": pending.as_ref().map(|r| int(r, "n")).unwrap_or(0),
                "pendingAmountCents": pending.as_ref().map(|r| int(r, "v")).unwrap_or(0),
                "activeProjects": active_projects.as_ref().map(|r| int(r, "n")).unwrap_or(0),
                "missingItems": missing_items.as_ref().map(|r| int(r, "n")).unwrap_or(0),
                "monthSpentCents": month_spent.as_ref().map(|r| int(r, "v")).unwrap_or(0),
                "month": month,
            },
            "missingGroups": missing_groups,
            "overdue": overdue,
            "upcoming": upcoming,
            "recent": recent,
        }))
    }
}
