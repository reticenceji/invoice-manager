//! 设置（餐标 / bootstrap / 类别 / 凭据类型 / 类别模板）。对应 Node 版 `src/repo.mjs` 第 1237–1426 行。

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, SecondsFormat, Utc};

use super::*;

use crate::error::{conflict, not_found};
use crate::validate::parse_amount_to_cents;

fn field<'a>(data: &'a Value, key: &str) -> &'a Value {
    data.get(key).unwrap_or(&Value::Null)
}

/// 对应 `safeSize(file)`：文件不存在或无法读取时返回 0。
fn safe_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

impl Repo {
    /// 对应 `getMealSettings()`。
    pub fn get_meal_settings(&self) -> AppResult<Value> {
        Ok(json!({
            "mealRateCents": self.read_meal_rate_cents(),
        }))
    }

    /// 全局每天餐标（元）；0 表示不计餐补。对应 `updateMealRate(value)`。
    pub fn update_meal_rate(&self, value: &Value) -> AppResult<Value> {
        let Some(cents) = parse_amount_to_cents(value, "每日餐标")? else {
            return Err(bad_request("每日餐标不能为空"));
        };
        run(
            self.conn(),
            "INSERT INTO app_settings (key, value) VALUES ('meal_rate_cents', ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [cents.to_string()],
        )?;
        self.get_meal_settings()
    }

    /// 对应 `getBootstrap()`。
    pub fn get_bootstrap(&self) -> AppResult<Value> {
        let credential_types: Vec<Value> = query_rows(
            self.conn(),
            "SELECT ct.id, ct.name, ct.builtin, ct.sort_order,
                    (SELECT COUNT(*) FROM item_requirements r WHERE r.credential_type_id = ct.id) AS req_usage,
                    (SELECT COUNT(*) FROM category_requirements cr WHERE cr.credential_type_id = ct.id) AS template_usage,
                    (SELECT COUNT(*) FROM attachments a WHERE a.credential_type_id = ct.id) AS attachment_usage
             FROM credential_types ct ORDER BY ct.sort_order ASC, ct.name ASC",
            [],
        )?
        .iter()
        .map(|row| {
            let req_usage = int(row, "req_usage");
            let template_usage = int(row, "template_usage");
            let attachment_usage = int(row, "attachment_usage");
            json!({
                "id": text(row, "id"),
                "name": text(row, "name"),
                "builtin": flag(row, "builtin"),
                "sortOrder": int(row, "sort_order"),
                "usage": req_usage + template_usage,
                "requirementUsage": req_usage,
                "templateUsage": template_usage,
                "attachmentUsage": attachment_usage,
            })
        })
        .collect();

        let mut categories: Vec<Value> = query_rows(
            self.conn(),
            "SELECT c.id, c.name, c.sort_order, c.builtin,
                    (SELECT COUNT(*) FROM items i WHERE i.category_id = c.id) AS item_count
             FROM categories c ORDER BY c.sort_order ASC, c.name ASC",
            [],
        )?
        .iter()
        .map(|row| {
            json!({
                "id": text(row, "id"),
                "name": text(row, "name"),
                "sortOrder": int(row, "sort_order"),
                "builtin": flag(row, "builtin"),
                "itemCount": int(row, "item_count"),
                "requirements": [],
            })
        })
        .collect();

        // 按 id 索引下标，将类别模板逐条挂载到对应类别的 requirements 数组中。
        let category_index: HashMap<String, usize> = categories
            .iter()
            .enumerate()
            .filter_map(|(index, cat)| {
                cat.get("id")
                    .and_then(Value::as_str)
                    .map(|id| (id.to_string(), index))
            })
            .collect();

        let template_rows = query_rows(
            self.conn(),
            "SELECT cr.category_id, cr.credential_type_id, cr.required, ct.name AS credential_type_name
             FROM category_requirements cr JOIN credential_types ct ON ct.id = cr.credential_type_id
             ORDER BY cr.sort_order ASC, ct.sort_order ASC",
            [],
        )?;
        for row in &template_rows {
            if let Some(&index) = category_index.get(text(row, "category_id")) {
                if let Some(reqs) = categories[index]
                    .get_mut("requirements")
                    .and_then(Value::as_array_mut)
                {
                    reqs.push(json!({
                        "credentialTypeId": text(row, "credential_type_id"),
                        "credentialName": text(row, "credential_type_name"),
                        "required": flag(row, "required"),
                    }));
                }
            }
        }

        let attachment_bytes = query_row(
            self.conn(),
            "SELECT COALESCE(SUM(size_bytes), 0) AS v FROM attachments",
            [],
        )?
        .map(|row| int(&row, "v"))
        .unwrap_or(0);

        let backups: Vec<Value> = self
            .list_backups()
            .into_iter()
            .map(|entry| {
                // 对齐 JS `stat.mtime.toISOString()`（毫秒精度 UTC）。
                let mtime = DateTime::<Utc>::from(entry.mtime)
                    .to_rfc3339_opts(SecondsFormat::Millis, true);
                json!({
                    "name": entry.name.unwrap_or_default(),
                    "sizeBytes": entry.size_bytes,
                    "mtime": mtime,
                })
            })
            .collect();

        let max_upload_mb = ((self.max_upload_bytes() as f64) / 1024.0 / 1024.0).round() as i64;

        Ok(json!({
            "credentialTypes": credential_types,
            "categories": categories,
            "reimbursementCategories": self.list_reimburse_categories()?,
            "settings": self.get_meal_settings()?,
            "dataFile": self.db_path().to_string_lossy().into_owned(),
            "dbSizeBytes": safe_size(self.db_path()),
            "attachmentBytes": attachment_bytes,
            "backups": backups,
            "maxUploadMB": max_upload_mb,
        }))
    }

    /// 对应 `createCategory(data = {})`。
    pub fn create_category(&self, data: &Value) -> AppResult<Value> {
        let name = required_text(field(data, "name"), "类别名称", 60)?;
        if query_row(
            self.conn(),
            "SELECT id FROM categories WHERE name = ? COLLATE NOCASE",
            [&name],
        )?
        .is_some()
        {
            return Err(conflict("类别已存在"));
        }
        let next = query_row(
            self.conn(),
            "SELECT COALESCE(MAX(sort_order), 0) + 10 AS next FROM categories",
            [],
        )?
        .map(|row| int(&row, "next"))
        .unwrap_or(10);
        let id = new_id();
        run(
            self.conn(),
            "INSERT INTO categories (id, name, sort_order, builtin) VALUES (?, ?, ?, 0)",
            params![id, name, next],
        )?;
        Ok(self
            .get_bootstrap()?
            .get("categories")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|cat| cat.get("id").and_then(Value::as_str) == Some(id.as_str()))
            })
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// 对应 `deleteCategory(id)`。
    pub fn delete_category(&self, id: &str) -> AppResult<Value> {
        let Some(category) = query_row(
            self.conn(),
            "SELECT id, name FROM categories WHERE id = ?",
            [id],
        )?
        else {
            return Err(not_found("类别不存在"));
        };
        let affected_items = query_row(
            self.conn(),
            "SELECT COUNT(*) AS n FROM items WHERE category_id = ?",
            [id],
        )?
        .map(|row| int(&row, "n"))
        .unwrap_or(0);
        let removed_requirements = query_row(
            self.conn(),
            "SELECT COUNT(*) AS n FROM category_requirements WHERE category_id = ?",
            [id],
        )?
        .map(|row| int(&row, "n"))
        .unwrap_or(0);
        // items.category_id 为 ON DELETE SET NULL，条目会变为“未分类”；类别模板随之级联删除。
        run(self.conn(), "DELETE FROM categories WHERE id = ?", [id])?;
        Ok(json!({
            "deleted": true,
            "name": text(&category, "name"),
            "affectedItems": affected_items,
            "removedRequirements": removed_requirements,
        }))
    }

    /// 对应 `createCredentialType(data = {})`。
    pub fn create_credential_type(&self, data: &Value) -> AppResult<Value> {
        let name = required_text(field(data, "name"), "凭据类型名称", 60)?;
        if query_row(
            self.conn(),
            "SELECT id FROM credential_types WHERE name = ? COLLATE NOCASE",
            [&name],
        )?
        .is_some()
        {
            return Err(conflict("凭据类型已存在"));
        }
        let next = query_row(
            self.conn(),
            "SELECT COALESCE(MAX(sort_order), 0) + 1 AS next FROM credential_types",
            [],
        )?
        .map(|row| int(&row, "next"))
        .unwrap_or(1);
        let id = new_id();
        run(
            self.conn(),
            "INSERT INTO credential_types (id, name, builtin, sort_order, created_at) VALUES (?, ?, 0, ?, ?)",
            params![id, name, next, now_iso()],
        )?;
        Ok(self
            .get_bootstrap()?
            .get("credentialTypes")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|t| t.get("id").and_then(Value::as_str) == Some(id.as_str()))
            })
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// 对应 `updateCredentialType(id, data = {})`。
    pub fn update_credential_type(&self, id: &str, data: &Value) -> AppResult<Value> {
        if query_row(
            self.conn(),
            "SELECT id FROM credential_types WHERE id = ?",
            [id],
        )?
        .is_none()
        {
            return Err(not_found("凭据类型不存在"));
        }
        let name = required_text(field(data, "name"), "凭据类型名称", 60)?;
        if query_row(
            self.conn(),
            "SELECT id FROM credential_types WHERE name = ? COLLATE NOCASE AND id != ?",
            params![name, id],
        )?
        .is_some()
        {
            return Err(conflict("凭据类型已存在"));
        }
        run(
            self.conn(),
            "UPDATE credential_types SET name = ? WHERE id = ?",
            params![name, id],
        )?;
        Ok(self
            .get_bootstrap()?
            .get("credentialTypes")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|t| t.get("id").and_then(Value::as_str) == Some(id))
            })
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// 对应 `deleteCredentialType(id)`。
    pub fn delete_credential_type(&self, id: &str) -> AppResult<Value> {
        if query_row(
            self.conn(),
            "SELECT * FROM credential_types WHERE id = ?",
            [id],
        )?
        .is_none()
        {
            return Err(not_found("凭据类型不存在"));
        }
        let req_usage = query_row(
            self.conn(),
            "SELECT COUNT(*) AS n FROM item_requirements WHERE credential_type_id = ?",
            [id],
        )?
        .map(|row| int(&row, "n"))
        .unwrap_or(0);
        let template_usage = query_row(
            self.conn(),
            "SELECT COUNT(*) AS n FROM category_requirements WHERE credential_type_id = ?",
            [id],
        )?
        .map(|row| int(&row, "n"))
        .unwrap_or(0);
        if req_usage > 0 || template_usage > 0 {
            let mut parts: Vec<String> = Vec::new();
            if req_usage > 0 {
                parts.push(format!("{req_usage} 个条目要求"));
            }
            if template_usage > 0 {
                parts.push(format!("{template_usage} 个类别模板"));
            }
            return Err(conflict(format!(
                "该凭据类型已被 {} 使用，无法删除。请先解除引用。",
                parts.join("、")
            )));
        }
        run(
            self.conn(),
            "DELETE FROM credential_types WHERE id = ?",
            [id],
        )?;
        Ok(json!({ "deleted": true }))
    }

    /// 对应 `setCategoryRequirements(categoryId, entries = [])`。
    pub fn set_category_requirements(
        &self,
        category_id: &str,
        entries: &[Value],
    ) -> AppResult<Value> {
        if query_row(
            self.conn(),
            "SELECT id FROM categories WHERE id = ?",
            [category_id],
        )?
        .is_none()
        {
            return Err(not_found("类别不存在"));
        }
        let mut seen: HashSet<String> = HashSet::new();
        let mut normalized: Vec<(String, bool)> = Vec::new();
        for entry in entries {
            // 对应 `String(entry.credential_type_id ?? entry.credentialTypeId ?? '')`：
            // 仅在缺失或 null 时回退到下一个候选键。
            let raw_type_id = entry
                .get("credential_type_id")
                .filter(|v| !v.is_null())
                .or_else(|| entry.get("credentialTypeId").filter(|v| !v.is_null()));
            let type_id = raw_type_id.map(js_to_string).unwrap_or_default();
            if type_id.is_empty() {
                return Err(bad_request("凭据模板缺少类型"));
            }
            if !seen.insert(type_id.clone()) {
                continue;
            }
            if query_row(
                self.conn(),
                "SELECT id FROM credential_types WHERE id = ?",
                [&type_id],
            )?
            .is_none()
            {
                return Err(bad_request("凭据类型不存在"));
            }
            normalized.push((type_id, parse_boolean_flag(field(entry, "required"), true)));
        }

        immediate_transaction(self.conn(), |conn| {
            run(
                conn,
                "DELETE FROM category_requirements WHERE category_id = ?",
                [category_id],
            )?;
            let mut insert = conn.prepare(
                "INSERT INTO category_requirements (category_id, credential_type_id, required, sort_order) VALUES (?, ?, ?, ?)",
            )?;
            for (index, (type_id, required)) in normalized.iter().enumerate() {
                insert.execute(params![
                    category_id,
                    type_id,
                    if *required { 1_i64 } else { 0_i64 },
                    index as i64,
                ])?;
            }
            Ok(())
        })?;

        Ok(self
            .get_bootstrap()?
            .get("categories")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|cat| cat.get("id").and_then(Value::as_str) == Some(category_id))
            })
            .cloned()
            .unwrap_or(Value::Null))
    }
}
