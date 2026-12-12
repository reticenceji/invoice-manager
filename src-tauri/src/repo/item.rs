//! 条目（items）数据访问。对应 Node 版 `src/repo.mjs` 第 672–838 行。

use super::*;

use crate::error::{bad_request, not_found};
use crate::validate::{id_or_null, one_of, optional_text, parse_amount_to_cents, parse_date_value, required_text};

fn field<'a>(data: &'a Value, key: &str) -> &'a Value {
    data.get(key).unwrap_or(&Value::Null)
}

impl Repo {
    /// 对应 `createItem(projectId, data = {})`。
    pub fn create_item(&self, project_id: &str, data: &Value) -> AppResult<Value> {
        if query_row(self.conn(), "SELECT id FROM projects WHERE id = ?", [project_id])?.is_none() {
            return Err(not_found("项目不存在"));
        }
        let title = required_text(field(data, "title"), "条目名称", 200)?;
        let expense_date = parse_date_value(field(data, "expense_date"), "发生日期", true)?.unwrap_or_default();
        let amount_cents = parse_amount_to_cents(field(data, "amount"), "金额")?;
        let category_id = id_or_null(field(data, "category_id"));
        if let Some(ref cid) = category_id {
            if query_row(self.conn(), "SELECT id FROM categories WHERE id = ?", [cid.as_str()])?.is_none() {
                return Err(bad_request("类别不存在"));
            }
        }
        let payee = optional_text(field(data, "payee"), "商户/收款方", 200)?;
        let note = optional_text(field(data, "note"), "备注", 2000)?;
        let invoice_no = optional_text(field(data, "invoice_no"), "发票号", 100)?;
        let reimburse_status = one_of(field(data, "reimburse_status"), &ITEM_STATUSES, "报销状态", Some("pending"))?;
        let deadline = parse_date_value(field(data, "deadline"), "报销截止日期", false)?;
        let reimburse_category_id = self.resolve_reimburse_category_id(
            data.get("reimburse_category_id"),
            category_id.as_deref(),
            &format!("{title} {payee}"),
        )?;
        let nights = self.parse_nights(field(data, "nights"))?;

        let requirements = if let Some(entries) = data.get("requirements").and_then(Value::as_array) {
            self.normalize_requirements(entries)?
        } else {
            let template: Vec<Value> = self
                .template_requirements(category_id.as_deref())?
                .into_iter()
                .map(|req| {
                    json!({
                        "credential_type_id": req.credential_type_id,
                        "required": req.required,
                    })
                })
                .collect();
            self.normalize_requirements(&template)?
        };

        let id = new_id();
        let now = now_iso();

        immediate_transaction(self.conn(), |conn| {
            run(
                conn,
                "INSERT INTO items (id, project_id, title, category_id, expense_date, amount_cents, payee, note,
                                    invoice_no, reimburse_status, deadline, reimburse_category_id, nights, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    id,
                    project_id,
                    title,
                    category_id,
                    expense_date,
                    amount_cents,
                    payee,
                    note,
                    invoice_no,
                    reimburse_status,
                    deadline,
                    reimburse_category_id,
                    nights,
                    now,
                    now,
                ],
            )?;
            let mut insert_requirement = conn.prepare(
                "INSERT INTO item_requirements (id, item_id, credential_type_id, required, satisfied_manual, note, sort_order)
                 VALUES (?, ?, ?, ?, 0, '', ?)",
            )?;
            for (index, req) in requirements.iter().enumerate() {
                insert_requirement.execute(params![
                    new_id(),
                    id,
                    req.credential_type_id,
                    if req.required { 1 } else { 0 },
                    index as i64,
                ])?;
            }
            Ok(())
        })?;

        self.get_item_detail(&id)?.ok_or_else(|| not_found("条目不存在"))
    }

    /// 对应 `updateItem(id, data = {})`。
    pub fn update_item(&self, id: &str, data: &Value) -> AppResult<Value> {
        let Some(existing) = query_row(self.conn(), "SELECT * FROM items WHERE id = ?", [id])? else {
            return Err(not_found("条目不存在"));
        };

        let mut fields: Vec<&str> = Vec::new();
        let mut params: Vec<rusqlite::types::Value> = Vec::new();

        if let Some(val) = data.get("title") {
            fields.push("title = ?");
            params.push(rusqlite::types::Value::from(required_text(val, "条目名称", 200)?));
        }
        if let Some(val) = data.get("category_id") {
            let category_id = id_or_null(val);
            if let Some(ref cid) = category_id {
                if query_row(self.conn(), "SELECT id FROM categories WHERE id = ?", [cid.as_str()])?.is_none() {
                    return Err(bad_request("类别不存在"));
                }
            }
            fields.push("category_id = ?");
            params.push(opt_text_param(category_id.as_deref()));
        }
        if let Some(val) = data.get("expense_date") {
            let expense_date = parse_date_value(val, "发生日期", true)?;
            fields.push("expense_date = ?");
            params.push(opt_text_param(expense_date.as_deref()));
        }
        if let Some(val) = data.get("amount") {
            fields.push("amount_cents = ?");
            params.push(opt_int_param(parse_amount_to_cents(val, "金额")?));
        }
        if let Some(val) = data.get("payee") {
            fields.push("payee = ?");
            params.push(rusqlite::types::Value::from(optional_text(val, "商户/收款方", 200)?));
        }
        if let Some(val) = data.get("note") {
            fields.push("note = ?");
            params.push(rusqlite::types::Value::from(optional_text(val, "备注", 2000)?));
        }
        if let Some(val) = data.get("invoice_no") {
            fields.push("invoice_no = ?");
            params.push(rusqlite::types::Value::from(optional_text(val, "发票号", 100)?));
        }
        if let Some(val) = data.get("reimburse_status") {
            fields.push("reimburse_status = ?");
            params.push(rusqlite::types::Value::from(one_of(val, &ITEM_STATUSES, "报销状态", None)?));
        }
        if let Some(val) = data.get("deadline") {
            let deadline = parse_date_value(val, "报销截止日期", false)?;
            fields.push("deadline = ?");
            params.push(opt_text_param(deadline.as_deref()));
        }
        if let Some(val) = data.get("reimburse_category_id") {
            let resolved = self.resolve_reimburse_category_id(
                Some(val),
                opt_text(&existing, "category_id").as_deref(),
                &format!("{} {}", text(&existing, "title"), text(&existing, "payee")),
            )?;
            fields.push("reimburse_category_id = ?");
            params.push(opt_text_param(resolved.as_deref()));
        }
        if let Some(val) = data.get("nights") {
            fields.push("nights = ?");
            params.push(opt_int_param(self.parse_nights(val)?));
        }

        if !fields.is_empty() {
            fields.push("updated_at = ?");
            params.push(rusqlite::types::Value::from(now_iso()));
            params.push(rusqlite::types::Value::from(id.to_string()));
            let sql = format!("UPDATE items SET {} WHERE id = ?", fields.join(", "));
            run(self.conn(), &sql, sql_params(params))?;
        }
        self.get_item_detail(id)?.ok_or_else(|| not_found("条目不存在"))
    }

    /// 对应 `deleteItem(id)`。
    pub fn delete_item(&self, id: &str) -> AppResult<Value> {
        let Some(existing) = query_row(self.conn(), "SELECT project_id FROM items WHERE id = ?", [id])? else {
            return Err(not_found("条目不存在"));
        };
        run(self.conn(), "DELETE FROM items WHERE id = ?", [id])?;
        Ok(json!({
            "deleted": true,
            "projectId": text(&existing, "project_id"),
        }))
    }

    /// 项目内批量流转报销状态：全部提交只推进待报销；全部报销推进待报销/已提交。
    /// 对应 `bulkUpdateItemStatus(projectId, status)`。
    pub fn bulk_update_item_status(&self, project_id: &str, status: &str) -> AppResult<Value> {
        if query_row(self.conn(), "SELECT id FROM projects WHERE id = ?", [project_id])?.is_none() {
            return Err(not_found("项目不存在"));
        }
        let target = one_of(
            &Value::String(status.to_string()),
            &["submitted", "reimbursed"],
            "报销状态",
            None,
        )?;
        let now = now_iso();
        let updated = if target == "submitted" {
            run(
                self.conn(),
                "UPDATE items SET reimburse_status = 'submitted', updated_at = ? WHERE project_id = ? AND reimburse_status = 'pending'",
                params![now, project_id],
            )?
        } else {
            run(
                self.conn(),
                "UPDATE items SET reimburse_status = 'reimbursed', updated_at = ? WHERE project_id = ? AND reimburse_status != 'reimbursed'",
                params![now, project_id],
            )?
        };
        Ok(json!({
            "status": target,
            "updated": updated,
        }))
    }
}
