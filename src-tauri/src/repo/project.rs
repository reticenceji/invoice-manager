//! 项目（projects）数据访问与条目详情查询。对应 Node 版 `src/repo.mjs` 第 262–392 行。

use super::*;

use crate::error::{bad_request, not_found};
use crate::validate::{one_of, parse_date_value, required_text};

fn field<'a>(data: &'a Value, key: &str) -> &'a Value {
    data.get(key).unwrap_or(&Value::Null)
}

impl Repo {
    /// 对应 `listProjects({ status, q } = {})`。
    pub fn list_projects(&self, status: Option<&str>, q: Option<&str>) -> AppResult<Vec<Value>> {
        let mut where_clauses: Vec<&str> = Vec::new();
        let mut params: Vec<rusqlite::types::Value> = Vec::new();

        // JS 的 `if (status)`：空字符串等同未传。
        if let Some(status) = status.filter(|s| !s.is_empty()) {
            if !PROJECT_STATUSES.contains(&status) {
                return Err(bad_request("项目状态不合法"));
            }
            where_clauses.push("p.status = ?");
            params.push(rusqlite::types::Value::from(status.to_string()));
        }

        for term in split_terms(q) {
            where_clauses.push("(p.name LIKE ? ESCAPE '\\' OR p.content LIKE ? ESCAPE '\\')");
            let like = format!("%{}%", like_escape(&term));
            params.push(rusqlite::types::Value::from(like.clone()));
            params.push(rusqlite::types::Value::from(like));
        }

        let where_sql = if where_clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", where_clauses.join(" AND "))
        };
        let sql = format!(
            "{}\n      {}\n      ORDER BY CASE p.status WHEN 'active' THEN 0 WHEN 'done' THEN 1 ELSE 2 END,\n               p.start_date DESC, p.created_at DESC",
            project_select(),
            where_sql
        );
        let meal_rate_cents = self.read_meal_rate_cents();
        let rows = query_rows(self.conn(), &sql, sql_params(params))?;
        Ok(rows.iter().map(|row| map_project(row, meal_rate_cents)).collect())
    }

    /// 对应 `getProject(id)`；找不到时返回 `None`。
    pub fn get_project(&self, id: &str) -> AppResult<Option<Value>> {
        let sql = format!("{} WHERE p.id = ?", project_select());
        let Some(row) = query_row(self.conn(), &sql, [id])? else {
            return Ok(None);
        };
        let mut project = map_project(&row, self.read_meal_rate_cents());

        let item_rows = query_rows(
            self.conn(),
            &format!("{ITEM_SELECT} WHERE i.project_id = ? ORDER BY i.expense_date ASC, i.created_at ASC, i.rowid ASC"),
            [id],
        )?;
        let requirement_rows = query_rows(
            self.conn(),
            &format!(
                "{REQUIREMENT_SELECT}\n         WHERE r.item_id IN (SELECT id FROM items WHERE project_id = ?)\n         ORDER BY r.sort_order ASC, ct.sort_order ASC"
            ),
            [id],
        )?;
        let attachment_rows = query_rows(
            self.conn(),
            &format!("{ATTACHMENT_META_FROM} WHERE project_id = ? ORDER BY created_at ASC"),
            [id],
        )?;

        let items = hydrate_items(&item_rows, &requirement_rows, &attachment_rows);
        let attachments: Vec<Value> = attachment_rows
            .iter()
            .filter(|row| row.get("item_id").is_none_or(Value::is_null))
            .map(map_attachment)
            .collect();

        let object = project.as_object_mut().expect("map_project 返回对象");
        object.insert("items".to_string(), Value::Array(items));
        object.insert("attachments".to_string(), Value::Array(attachments));
        Ok(Some(project))
    }

    /// 对应 `createProject(data = {})`。
    pub fn create_project(&self, data: &Value) -> AppResult<Value> {
        let name = required_text(field(data, "name"), "项目名称", 100)?;
        let content = required_text(field(data, "content"), "项目内容", 5000)?;
        let start_date = parse_date_value(field(data, "start_date"), "开始日期", true)?.unwrap_or_default();
        let end_date = parse_date_value(field(data, "end_date"), "结束日期", false)?;
        if let Some(ref end) = end_date {
            if end.as_str() < start_date.as_str() {
                return Err(bad_request("结束日期不能早于开始日期"));
            }
        }
        let status = one_of(field(data, "status"), &PROJECT_STATUSES, "项目状态", Some("active"))?;
        let meal_days = self.parse_meal_days(field(data, "meal_days"))?;

        let id = new_id();
        let now = now_iso();
        run(
            self.conn(),
            "INSERT INTO projects (id, name, start_date, end_date, content, status, meal_days, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![id, name, start_date, end_date, content, status, meal_days, now, now],
        )?;
        self.get_project(&id)?.ok_or_else(|| not_found("项目不存在"))
    }

    /// 对应 `updateProject(id, data = {})`。
    pub fn update_project(&self, id: &str, data: &Value) -> AppResult<Value> {
        let Some(existing) = query_row(self.conn(), "SELECT * FROM projects WHERE id = ?", [id])? else {
            return Err(not_found("项目不存在"));
        };

        let mut fields: Vec<&str> = Vec::new();
        let mut params: Vec<rusqlite::types::Value> = Vec::new();

        if let Some(val) = data.get("name") {
            fields.push("name = ?");
            params.push(rusqlite::types::Value::from(required_text(val, "项目名称", 100)?));
        }
        if let Some(val) = data.get("content") {
            fields.push("content = ?");
            params.push(rusqlite::types::Value::from(required_text(val, "项目内容", 5000)?));
        }
        let mut start_date = opt_text(&existing, "start_date");
        if let Some(val) = data.get("start_date") {
            start_date = parse_date_value(val, "开始日期", true)?;
            fields.push("start_date = ?");
            params.push(opt_text_param(start_date.as_deref()));
        }
        let mut end_date = opt_text(&existing, "end_date");
        if let Some(val) = data.get("end_date") {
            end_date = parse_date_value(val, "结束日期", false)?;
            fields.push("end_date = ?");
            params.push(opt_text_param(end_date.as_deref()));
        }
        if let (Some(ref end), Some(ref start)) = (&end_date, &start_date) {
            if end < start {
                return Err(bad_request("结束日期不能早于开始日期"));
            }
        }
        if let Some(val) = data.get("status") {
            fields.push("status = ?");
            params.push(rusqlite::types::Value::from(one_of(val, &PROJECT_STATUSES, "项目状态", None)?));
        }
        if let Some(val) = data.get("meal_days") {
            fields.push("meal_days = ?");
            params.push(opt_int_param(self.parse_meal_days(val)?));
        }

        if fields.is_empty() {
            return self.get_project(id)?.ok_or_else(|| not_found("项目不存在"));
        }
        fields.push("updated_at = ?");
        params.push(rusqlite::types::Value::from(now_iso()));
        params.push(rusqlite::types::Value::from(id.to_string()));
        let sql = format!("UPDATE projects SET {} WHERE id = ?", fields.join(", "));
        run(self.conn(), &sql, sql_params(params))?;
        self.get_project(id)?.ok_or_else(|| not_found("项目不存在"))
    }

    /// 对应 `deleteProject(id)`。
    pub fn delete_project(&self, id: &str) -> AppResult<Value> {
        let Some(project) = self.get_project(id)? else {
            return Err(not_found("项目不存在"));
        };
        run(self.conn(), "DELETE FROM projects WHERE id = ?", [id])?;
        Ok(json!({
            "deleted": true,
            "attachmentCount": project["attachmentCount"],
        }))
    }

    /// 对应 `getItemDetail(id)`；找不到时返回 `None`。
    pub fn get_item_detail(&self, id: &str) -> AppResult<Option<Value>> {
        let Some(row) = query_row(self.conn(), "SELECT project_id FROM items WHERE id = ?", [id])? else {
            return Ok(None);
        };
        let Some(project) = self.get_project(text(&row, "project_id"))? else {
            return Ok(None);
        };
        let found = project
            .get("items")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().find(|item| item.get("id").and_then(Value::as_str) == Some(id)))
            .cloned();
        Ok(found)
    }
}
