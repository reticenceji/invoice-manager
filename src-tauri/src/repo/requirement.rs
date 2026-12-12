//! 凭据要求（item_requirements）数据访问。对应 Node 版 `src/repo.mjs` 第 839–893 行。

use super::*;

use crate::error::{conflict, not_found};
use crate::validate::{optional_text, parse_boolean_flag};

fn field<'a>(data: &'a Value, key: &str) -> &'a Value {
    data.get(key).unwrap_or(&Value::Null)
}

impl Repo {
    /// 对应 `addRequirement(itemId, data = {})`。
    pub fn add_requirement(&self, item_id: &str, data: &Value) -> AppResult<Value> {
        if query_row(self.conn(), "SELECT id FROM items WHERE id = ?", [item_id])?.is_none() {
            return Err(not_found("条目不存在"));
        }
        let type_id = self.resolve_credential_type(data)?;
        if query_row(
            self.conn(),
            "SELECT id FROM item_requirements WHERE item_id = ? AND credential_type_id = ?",
            params![item_id, type_id],
        )?
        .is_some()
        {
            return Err(conflict("该凭据要求已存在"));
        }
        let required = parse_boolean_flag(field(data, "required"), true);
        let note = optional_text(field(data, "note"), "凭据备注", 500)?;
        let next = query_row(
            self.conn(),
            "SELECT COALESCE(MAX(sort_order), 0) + 1 AS next FROM item_requirements WHERE item_id = ?",
            [item_id],
        )?
        .map(|row| int(&row, "next"))
        .unwrap_or(1);
        let id = new_id();
        run(
            self.conn(),
            "INSERT INTO item_requirements (id, item_id, credential_type_id, required, satisfied_manual, note, sort_order)
             VALUES (?, ?, ?, ?, 0, ?, ?)",
            params![id, item_id, type_id, if required { 1 } else { 0 }, note, next],
        )?;
        Ok(json!({
            "requirement": { "id": id },
            "item": self.get_item_detail(item_id)?,
        }))
    }

    /// 对应 `updateRequirement(id, data = {})`。
    pub fn update_requirement(&self, id: &str, data: &Value) -> AppResult<Value> {
        let Some(existing) = query_row(self.conn(), "SELECT * FROM item_requirements WHERE id = ?", [id])? else {
            return Err(not_found("凭据要求不存在"));
        };

        let mut fields: Vec<&str> = Vec::new();
        let mut params: Vec<rusqlite::types::Value> = Vec::new();

        if let Some(val) = data.get("required") {
            fields.push("required = ?");
            params.push(rusqlite::types::Value::from(if parse_boolean_flag(val, true) { 1_i64 } else { 0_i64 }));
        }
        if let Some(val) = data.get("satisfied_manual") {
            fields.push("satisfied_manual = ?");
            params.push(rusqlite::types::Value::from(if parse_boolean_flag(val, false) { 1_i64 } else { 0_i64 }));
        }
        if let Some(val) = data.get("note") {
            fields.push("note = ?");
            params.push(rusqlite::types::Value::from(optional_text(val, "凭据备注", 500)?));
        }

        if !fields.is_empty() {
            params.push(rusqlite::types::Value::from(id.to_string()));
            let sql = format!("UPDATE item_requirements SET {} WHERE id = ?", fields.join(", "));
            run(self.conn(), &sql, sql_params(params))?;
        }
        Ok(json!({
            "item": self.get_item_detail(text(&existing, "item_id"))?,
        }))
    }

    /// 对应 `deleteRequirement(id)`。
    pub fn delete_requirement(&self, id: &str) -> AppResult<Value> {
        let Some(existing) = query_row(self.conn(), "SELECT item_id FROM item_requirements WHERE id = ?", [id])? else {
            return Err(not_found("凭据要求不存在"));
        };
        run(self.conn(), "DELETE FROM item_requirements WHERE id = ?", [id])?;
        Ok(json!({
            "deleted": true,
            "item": self.get_item_detail(text(&existing, "item_id"))?,
        }))
    }
}
