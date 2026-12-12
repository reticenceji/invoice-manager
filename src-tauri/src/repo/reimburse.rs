//! 报销分类与汇总（CRUD / autoClassifyProjectItems / reimburseSummary）。对应 Node 版 `src/repo.mjs` 第 469–637 行。

use std::collections::HashMap;

use super::*;

use crate::chinese_amount::amount_to_chinese_words;
use crate::error::{conflict, not_found};
use crate::validate::one_of;

fn field<'a>(data: &'a Value, key: &str) -> &'a Value {
    data.get(key).unwrap_or(&Value::Null)
}

impl Repo {
    /// 对应 `createReimburseCategory(data = {})`。
    pub fn create_reimburse_category(&self, data: &Value) -> AppResult<Value> {
        let name = required_text(field(data, "name"), "报销分类名称", 60)?;
        if query_row(
            self.conn(),
            "SELECT id FROM reimburse_categories WHERE name = ? COLLATE NOCASE",
            [&name],
        )?
        .is_some()
        {
            return Err(conflict("报销分类已存在"));
        }
        let count_mode = one_of(
            field(data, "count_mode"),
            &REIMBURSE_COUNT_MODES,
            "统计方式",
            Some("count"),
        )?;
        let next = query_row(
            self.conn(),
            "SELECT COALESCE(MAX(sort_order), 0) + 10 AS next FROM reimburse_categories",
            [],
        )?
        .map(|row| int(&row, "next"))
        .unwrap_or(10);
        let id = new_id();
        run(
            self.conn(),
            "INSERT INTO reimburse_categories (id, name, sort_order, builtin, count_mode, created_at) VALUES (?, ?, ?, 0, ?, ?)",
            params![id, name, next, count_mode, now_iso()],
        )?;
        Ok(self
            .get_bootstrap()?
            .get("reimbursementCategories")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id.as_str()))
            })
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// 对应 `updateReimburseCategory(id, data = {})`。
    pub fn update_reimburse_category(&self, id: &str, data: &Value) -> AppResult<Value> {
        if query_row(
            self.conn(),
            "SELECT id FROM reimburse_categories WHERE id = ?",
            [id],
        )?
        .is_none()
        {
            return Err(not_found("报销分类不存在"));
        }
        let mut fields: Vec<&str> = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(raw_name) = data.get("name") {
            let name = required_text(raw_name, "报销分类名称", 60)?;
            if query_row(
                self.conn(),
                "SELECT id FROM reimburse_categories WHERE name = ? COLLATE NOCASE AND id != ?",
                params![name, id],
            )?
            .is_some()
            {
                return Err(conflict("报销分类已存在"));
            }
            fields.push("name = ?");
            values.push(name.into());
        }
        if let Some(raw_count_mode) = data.get("count_mode") {
            let count_mode = one_of(raw_count_mode, &REIMBURSE_COUNT_MODES, "统计方式", None)?;
            fields.push("count_mode = ?");
            values.push(count_mode.into());
        }
        if !fields.is_empty() {
            values.push(id.to_string().into());
            run(
                self.conn(),
                &format!(
                    "UPDATE reimburse_categories SET {} WHERE id = ?",
                    fields.join(", ")
                ),
                sql_params(values),
            )?;
        }
        Ok(self
            .get_bootstrap()?
            .get("reimbursementCategories")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
            })
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// 对应 `deleteReimburseCategory(id)`。
    pub fn delete_reimburse_category(&self, id: &str) -> AppResult<Value> {
        let Some(category) = query_row(
            self.conn(),
            "SELECT id, name FROM reimburse_categories WHERE id = ?",
            [id],
        )?
        else {
            return Err(not_found("报销分类不存在"));
        };
        let affected_items = query_row(
            self.conn(),
            "SELECT COUNT(*) AS n FROM items WHERE reimburse_category_id = ?",
            [id],
        )?
        .map(|row| int(&row, "n"))
        .unwrap_or(0);
        // items.reimburse_category_id 为 ON DELETE SET NULL，条目会变为“未分类”。
        run(
            self.conn(),
            "DELETE FROM reimburse_categories WHERE id = ?",
            [id],
        )?;
        Ok(json!({
            "deleted": true,
            "name": text(&category, "name"),
            "affectedItems": affected_items,
        }))
    }

    /// 把项目内未设置报销分类的条目按类别+关键词自动归类。对应 `autoClassifyProjectItems(projectId)`。
    pub fn auto_classify_project_items(&self, project_id: &str) -> AppResult<Value> {
        if query_row(
            self.conn(),
            "SELECT id FROM projects WHERE id = ?",
            [project_id],
        )?
        .is_none()
        {
            return Err(not_found("项目不存在"));
        }
        let rows = query_rows(
            self.conn(),
            "SELECT id, category_id, title, payee FROM items WHERE project_id = ? AND reimburse_category_id IS NULL",
            [project_id],
        )?;
        let mut update = self
            .conn()
            .prepare("UPDATE items SET reimburse_category_id = ?, updated_at = ? WHERE id = ?")?;
        let mut updated: usize = 0;
        for row in &rows {
            // 对应 `${row.title} ${row.payee ?? ''}`：payee 为 NULL 时按空串拼接。
            let haystack = format!("{} {}", text(row, "title"), text(row, "payee"));
            if let Some(reimburse_id) =
                self.auto_reimburse_category_id(opt_text(row, "category_id").as_deref(), &haystack)?
            {
                update.execute(params![reimburse_id, now_iso(), text(row, "id")])?;
                updated += 1;
            }
        }
        Ok(json!({
            "updated": updated,
            "total": rows.len(),
        }))
    }

    /// 项目报销汇总：每个分类的单据数量（或天数）与申报金额，并计入项目级餐饮补助。
    /// 对应 `reimburseSummary(projectId)`。
    pub fn reimburse_summary(&self, project_id: &str) -> AppResult<Value> {
        let Some(project) = query_row(
            self.conn(),
            "SELECT id, name, start_date, end_date, meal_days FROM projects WHERE id = ?",
            [project_id],
        )?
        else {
            return Err(not_found("项目不存在"));
        };

        let meal_rate_cents = self.read_meal_rate_cents();
        let trip = trip_days(
            text(&project, "start_date"),
            opt_text(&project, "end_date").as_deref(),
        );
        let custom_meal_days = opt_int(&project, "meal_days");
        let meal_days = custom_meal_days.unwrap_or(trip);
        let meal_cents = meal_days * meal_rate_cents;

        let agg = query_rows(
            self.conn(),
            "SELECT reimburse_category_id AS id, COUNT(*) AS item_count,
                    COALESCE(SUM(amount_cents), 0) AS total_cents,
                    COALESCE(SUM(COALESCE(nights, 1)), 0) AS nights
             FROM items WHERE project_id = ? AND reimburse_category_id IS NOT NULL
             GROUP BY reimburse_category_id",
            [project_id],
        )?;
        let by_id: HashMap<String, Row> = agg
            .into_iter()
            .map(|row| (text(&row, "id").to_string(), row))
            .collect();

        let categories = self.list_reimburse_categories()?;
        let mut rows: Vec<Value> = Vec::with_capacity(categories.len() + 1);
        let mut items_classified_total_cents: i64 = 0;
        let mut classified_item_count: i64 = 0;
        for (index, category) in categories.iter().enumerate() {
            let category_id = category.get("id").and_then(Value::as_str).unwrap_or("");
            let stats = by_id.get(category_id);
            let item_count = stats.map(|s| int(s, "item_count")).unwrap_or(0);
            let total_cents = stats.map(|s| int(s, "total_cents")).unwrap_or(0);
            let nights = stats.map(|s| int(s, "nights")).unwrap_or(0);
            items_classified_total_cents += total_cents;
            classified_item_count += item_count;
            rows.push(json!({
                "label": (index + 1).to_string(),
                "id": category_id,
                "name": category.get("name").and_then(Value::as_str).unwrap_or(""),
                "countMode": category.get("countMode").and_then(Value::as_str).unwrap_or(""),
                "itemCount": item_count,
                "totalCents": total_cents,
                "nights": nights,
            }));
        }

        let unclassified = query_row(
            self.conn(),
            "SELECT COUNT(*) AS item_count, COALESCE(SUM(amount_cents), 0) AS total_cents
             FROM items WHERE project_id = ? AND reimburse_category_id IS NULL",
            [project_id],
        )?;
        let unclassified_item_count = unclassified
            .as_ref()
            .map(|row| int(row, "item_count"))
            .unwrap_or(0);
        let unclassified_total_cents = unclassified
            .as_ref()
            .map(|row| int(row, "total_cents"))
            .unwrap_or(0);

        // 条目金额合计（不含餐饮补助），用于和项目级餐补分开核对。
        let items_total_cents = items_classified_total_cents + unclassified_total_cents;

        // 餐饮补助直接属于项目：天数 × 全局每天餐标，作为汇总表中的独立一行。
        if meal_days > 0 {
            rows.push(json!({
                "label": (rows.len() + 1).to_string(),
                "id": "meal_allowance",
                "kind": "meal",
                "name": "餐饮补助",
                "countMode": "days",
                "itemCount": 0,
                "totalCents": meal_cents,
                "nights": meal_days,
                "mealRateCents": meal_rate_cents,
            }));
        }

        let total_cents = items_total_cents + meal_cents;
        // 项目总金额 = 条目金额合计 + 餐饮补助，用于一致性检查。
        let project_total_cents = query_row(
            self.conn(),
            "SELECT COALESCE(SUM(amount_cents), 0) AS v FROM items WHERE project_id = ?",
            [project_id],
        )?
        .map(|row| int(&row, "v"))
        .unwrap_or(0)
            + meal_cents;

        Ok(json!({
            "projectName": text(&project, "name"),
            "rows": rows,
            "unclassified": {
                "itemCount": unclassified_item_count,
                "totalCents": unclassified_total_cents,
            },
            "meal": {
                "days": meal_days,
                "tripDays": trip,
                "customDays": custom_meal_days,
                "rateCents": meal_rate_cents,
                "cents": meal_cents,
            },
            "total": {
                "itemCount": classified_item_count + unclassified_item_count,
                "itemsTotalCents": items_total_cents,
                "mealCents": meal_cents,
                "totalCents": total_cents,
                "totalAmountWords": amount_to_chinese_words(total_cents),
                "projectTotalCents": project_total_cents,
                "matchesProjectTotal": total_cents == project_total_cents,
            },
        }))
    }
}
