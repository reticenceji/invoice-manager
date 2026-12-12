//! 附件（attachments）数据访问与项目材料导出查询。对应 Node 版 `src/repo.mjs` 第 894–1002 行。

use super::*;

use crate::error::{bad_request, not_found};
use crate::jscompat::{js_trim, utf16_slice};
use crate::material::Material;
use crate::validate::normalize_filename;

pub struct AttachmentInput {
    pub project_id: Option<String>,
    pub item_id: Option<String>,
    pub credential_type_id: Option<String>,
    pub filename: String,
    pub mime: String,
    pub data: Vec<u8>,
}

/// 对应 getAttachment 返回的原始行：row 是 SELECT * 的行对象（不含 data），data 是附件字节。
pub struct Attachment {
    pub row: Row,
    pub data: Vec<u8>,
}

impl Attachment {
    pub fn filename(&self) -> &str {
        text(&self.row, "filename")
    }

    pub fn mime(&self) -> &str {
        text(&self.row, "mime")
    }
}

impl Repo {
    /// 对应 `addAttachment({ projectId, itemId, credentialTypeId, filename, mime, data } = {})`。
    pub fn add_attachment(&self, input: &AttachmentInput) -> AppResult<Value> {
        if input.data.is_empty() {
            return Err(bad_request("附件内容为空"));
        }
        if input.data.len() as i64 > self.max_upload_bytes() {
            let max_mb = ((self.max_upload_bytes() as f64) / 1024.0 / 1024.0).round() as i64;
            return Err(bad_request(format!("附件超过大小限制（{max_mb}MB）")));
        }

        // JS 的 `if (itemId)` / `if (!projectId)` 是真假值判断，空字符串等同于未传。
        let item_id = input.item_id.as_deref().filter(|s| !s.is_empty());
        let project_id = input.project_id.as_deref().filter(|s| !s.is_empty());
        let mut credential_type_id = input.credential_type_id.as_deref().filter(|s| !s.is_empty());

        let project: String;
        if let Some(item_id) = item_id {
            let Some(item) = query_row(self.conn(), "SELECT id, project_id FROM items WHERE id = ?", [item_id])? else {
                return Err(not_found("条目不存在"));
            };
            project = text(&item, "project_id").to_string();
            if let Some(ct_id) = credential_type_id {
                if query_row(self.conn(), "SELECT id FROM credential_types WHERE id = ?", [ct_id])?.is_none() {
                    return Err(bad_request("凭据类型不存在"));
                }
            }
        } else {
            let Some(project_id) = project_id else {
                return Err(bad_request("缺少项目或条目参数"));
            };
            if query_row(self.conn(), "SELECT id FROM projects WHERE id = ?", [project_id])?.is_none() {
                return Err(not_found("项目不存在"));
            }
            project = project_id.to_string();
            credential_type_id = None;
        }

        let safe_name = normalize_filename(&Value::String(input.filename.clone()), "附件");
        let raw_mime = if input.mime.is_empty() {
            "application/octet-stream"
        } else {
            input.mime.as_str()
        };
        let first_part = js_trim(raw_mime.split(';').next().unwrap_or(""));
        let trimmed_mime = utf16_slice(first_part, 0, 120);
        let safe_mime = if trimmed_mime.is_empty() {
            "application/octet-stream"
        } else {
            &trimmed_mime
        };

        let id = new_id();
        let created_at = now_iso();
        run(
            self.conn(),
            "INSERT INTO attachments (id, project_id, item_id, credential_type_id, filename, mime, size_bytes, sha256, data, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                id,
                project,
                item_id,
                credential_type_id,
                safe_name,
                safe_mime,
                input.data.len() as i64,
                crate::db::sha256_hex(&input.data),
                input.data.as_slice(),
                created_at,
            ],
        )?;

        let row = query_row(
            self.conn(),
            &format!("{ATTACHMENT_META_FROM} WHERE id = ?"),
            [id.as_str()],
        )?
        .ok_or_else(|| not_found("附件不存在"))?;
        Ok(map_attachment(&row))
    }

    /// 对应 `getAttachment(id)`；找不到时返回 `None`。
    pub fn get_attachment(&self, id: &str) -> AppResult<Option<Attachment>> {
        let mut stmt = self.conn().prepare("SELECT * FROM attachments WHERE id = ?")?;
        let columns: Vec<String> = stmt.column_names().map(str::to_string).collect();
        let mut rows = stmt.query([id])?;
        let Some(db_row) = rows.next()? else {
            return Ok(None);
        };

        let mut map = Row::new();
        let mut data = Vec::new();
        for (index, name) in columns.iter().enumerate() {
            if name == "data" {
                data = db_row.get::<_, Vec<u8>>(index)?;
                continue;
            }
            let val = match db_row.get_ref(index)? {
                rusqlite::types::ValueRef::Null => Value::Null,
                rusqlite::types::ValueRef::Integer(n) => n.into(),
                rusqlite::types::ValueRef::Real(n) => n.into(),
                rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
                rusqlite::types::ValueRef::Blob(b) => Value::Array(b.iter().map(|byte| Value::from(*byte)).collect()),
            };
            map.insert(name.clone(), val);
        }
        Ok(Some(Attachment { row: map, data }))
    }

    /// 对应 `deleteAttachment(id)`。
    pub fn delete_attachment(&self, id: &str) -> AppResult<Value> {
        let Some(row) = query_row(
            self.conn(),
            "SELECT item_id, project_id FROM attachments WHERE id = ?",
            [id],
        )?
        else {
            return Err(not_found("附件不存在"));
        };
        run(self.conn(), "DELETE FROM attachments WHERE id = ?", [id])?;
        Ok(json!({
            "deleted": true,
            "itemId": opt(&row, "item_id"),
            "projectId": text(&row, "project_id"),
        }))
    }

    /// 按“项目附件 → 条目（按发生日期）→ 凭据要求顺序 → 其他附件”的顺序，
    /// 取出项目全部附件及文件内容，供导出 PDF 使用。
    /// 对应 `listProjectMaterials(projectId)`。
    pub fn list_project_materials(&self, project_id: &str) -> AppResult<(Value, Vec<Material>)> {
        let Some(project_row) = query_row(
            self.conn(),
            "SELECT id, name, start_date, end_date, status FROM projects WHERE id = ?",
            [project_id],
        )?
        else {
            return Err(not_found("项目不存在"));
        };

        let project = json!({
            "id": text(&project_row, "id"),
            "name": text(&project_row, "name"),
            "startDate": text(&project_row, "start_date"),
            "endDate": opt(&project_row, "end_date"),
            "status": text(&project_row, "status"),
        });

        let mut stmt = self.conn().prepare(
            "SELECT a.id, a.item_id, a.credential_type_id, a.filename, a.mime, a.size_bytes, a.data, a.created_at,
                    i.title AS item_title, i.expense_date,
                    ct.name AS credential_name
             FROM attachments a
             LEFT JOIN items i ON i.id = a.item_id
             LEFT JOIN item_requirements r
               ON r.item_id = a.item_id AND r.credential_type_id = a.credential_type_id
             LEFT JOIN credential_types ct ON ct.id = a.credential_type_id
             WHERE a.project_id = ?
             ORDER BY CASE WHEN a.item_id IS NULL THEN 0 ELSE 1 END,
                      i.expense_date ASC, i.created_at ASC,
                      CASE WHEN a.item_id IS NULL THEN 0 WHEN r.id IS NULL THEN 1 ELSE 0 END,
                      r.sort_order ASC, a.created_at ASC, a.rowid ASC",
        )?;
        let rows = stmt.query_map([project_id], |row| {
            Ok(Material {
                filename: row.get::<_, String>("filename")?,
                mime: row.get::<_, String>("mime")?,
                data: row.get::<_, Vec<u8>>("data")?,
            })
        })?;
        let materials = rows.collect::<rusqlite::Result<Vec<Material>>>()?;
        Ok((project, materials))
    }
}
