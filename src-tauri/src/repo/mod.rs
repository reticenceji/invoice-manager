//! 项目/条目/凭据/附件/搜索/统计的数据访问层。对应 Node 版 `src/repo.mjs`。
//!
//! 约定：
//! - SQL 语句原样搬运；
//! - 查询结果先转成“行对象”（`Row`：列名 → JSON 值），再像 JS 版那样按列名取值，
//!   便于逐行对照原实现；
//! - 对外返回的 JSON 字段名与顺序与 Node 版对象字面量保持一致。
//!
//! 文件划分：`repo/mod.rs` 放公共常量、工具与跨模块共用的小函数；
//! `project.rs` / `item.rs` / `requirement.rs` / `attachment.rs` / `reimburse.rs` /
//! `search.rs` / `dashboard.rs` / `settings.rs` 各自对应 `repo.mjs` 里的同名分区。

pub mod attachment;
pub mod dashboard;
pub mod item;
pub mod project;
pub mod reimburse;
pub mod requirement;
pub mod search;
pub mod settings;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::config::now_iso;
use crate::db::{DEFAULT_MEAL_RATE_CENTS, backup_database, list_backups as list_backup_files, BackupEntry};
use crate::error::{bad_request, AppResult};
use crate::jscompat::{is_js_whitespace, js_number, js_to_number, js_to_string};
use crate::validate::{parse_boolean_flag, required_text};

/// 查询结果的一行：列名 → 值（整数、文本、NULL）。
pub type Row = Map<String, Value>;

pub const PROJECT_STATUSES: [&str; 3] = ["active", "done", "archived"];
pub const ITEM_STATUSES: [&str; 3] = ["pending", "submitted", "reimbursed"];
pub const EVIDENCE_FILTERS: [&str; 3] = ["all", "missing", "complete"];
pub const REIMBURSE_COUNT_MODES: [&str; 2] = ["count", "days"];

/// 搜索排序方式（SORT_ORDERS）；未知 key 回退到 `date_desc`。
pub fn sort_order(key: &str) -> &'static str {
    match key {
        "date_asc" => "i.expense_date ASC, i.created_at ASC",
        "amount_desc" => "i.amount_cents IS NULL, i.amount_cents DESC, i.expense_date DESC",
        "amount_asc" => "i.amount_cents IS NULL, i.amount_cents ASC, i.expense_date DESC",
        "newest" => "i.created_at DESC",
        _ => "i.expense_date DESC, i.created_at DESC",
    }
}

const PROJECT_AGGREGATES: &str = "
  (SELECT COUNT(*) FROM items i WHERE i.project_id = p.id) AS item_count,
  (SELECT COALESCE(SUM(i.amount_cents), 0) FROM items i WHERE i.project_id = p.id) AS items_total_cents,
  (SELECT COUNT(*) FROM items i WHERE i.project_id = p.id AND i.amount_cents IS NULL) AS missing_amount_count,
  (SELECT COUNT(*) FROM item_requirements r JOIN items i ON i.id = r.item_id
     WHERE i.project_id = p.id AND r.required = 1) AS required_total,
  (SELECT COUNT(*) FROM item_requirements r JOIN items i ON i.id = r.item_id
     WHERE i.project_id = p.id AND r.required = 1
       AND (r.satisfied_manual = 1 OR EXISTS (
         SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
       ))) AS required_done,
  (SELECT COUNT(*) FROM item_requirements r JOIN items i ON i.id = r.item_id
     WHERE i.project_id = p.id AND r.required = 1 AND r.satisfied_manual = 0
       AND NOT EXISTS (
         SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
       )) AS missing_required,
  (SELECT COUNT(*) FROM items i WHERE i.project_id = p.id AND NOT EXISTS (
     SELECT 1 FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1 AND r.satisfied_manual = 0
       AND NOT EXISTS (
         SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
       )
  )) AS ready_items,
  (SELECT COUNT(*) FROM attachments a WHERE a.project_id = p.id) AS attachment_count
";

/// `PROJECT_SELECT`：带上汇总统计的项目查询。
pub fn project_select() -> String {
    format!(
        "\n  SELECT p.id, p.name, p.start_date, p.end_date, p.content, p.status, p.meal_days,\n         \
         p.created_at, p.updated_at,\n  {PROJECT_AGGREGATES}\n  FROM projects p\n  "
    )
}

pub const ITEM_SELECT: &str = "
  SELECT i.id, i.project_id, i.title, i.category_id, c.name AS category_name,
         i.expense_date, i.amount_cents, i.payee, i.note, i.invoice_no,
         i.reimburse_status, i.deadline, i.reimburse_category_id, rc.name AS reimburse_category_name,
         rc.count_mode AS reimburse_count_mode, i.nights, i.created_at, i.updated_at,
         (SELECT COUNT(*) FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1) AS req_required,
         (SELECT COUNT(*) FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1
            AND (r.satisfied_manual = 1 OR EXISTS (
              SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
            ))) AS req_done,
         (SELECT COUNT(*) FROM attachments a WHERE a.item_id = i.id) AS attachment_count
  FROM items i
  LEFT JOIN categories c ON c.id = i.category_id
  LEFT JOIN reimburse_categories rc ON rc.id = i.reimburse_category_id
";

pub const REQUIREMENT_SELECT: &str = "
  SELECT r.id, r.item_id, r.credential_type_id, ct.name AS credential_type_name,
         r.required, r.satisfied_manual, r.note, r.sort_order
  FROM item_requirements r
  JOIN credential_types ct ON ct.id = r.credential_type_id
";

/// 查询附件元信息的 FROM 子句（不含 data）。
pub const ATTACHMENT_META_FROM: &str = "
  SELECT id, project_id, item_id, credential_type_id, filename, mime, size_bytes, sha256, created_at
  FROM attachments
";

/* ── 查询与行对象 ────────────────────────────────────────────────────── */

fn value_ref_to_json(value: rusqlite::types::ValueRef<'_>) -> rusqlite::Result<Value> {
    Ok(match value {
        rusqlite::types::ValueRef::Null => Value::Null,
        rusqlite::types::ValueRef::Integer(number) => number.into(),
        rusqlite::types::ValueRef::Real(number) => number.into(),
        rusqlite::types::ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned().into(),
        rusqlite::types::ValueRef::Blob(bytes) => {
            Value::Array(bytes.iter().map(|byte| Value::from(*byte)).collect())
        }
    })
}

/// 执行查询，把每一行转成 `{ 列名: 值 }`（等价于 node:sqlite 返回的 row 对象）。
pub fn query_rows(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> AppResult<Vec<Row>> {
    let mut stmt = conn.prepare(sql)?;
    let columns: Vec<String> = stmt.column_names().map(str::to_string).collect();
    let rows = stmt.query_map(params, |row| {
        let mut map = Row::new();
        for (index, name) in columns.iter().enumerate() {
            map.insert(name.clone(), value_ref_to_json(row.get_ref(index)?)?);
        }
        Ok(map)
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<Row>>>()?;
    Ok(rows)
}

/// `stmt.get(...)`：没有匹配的行时返回 None。
pub fn query_row(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> AppResult<Option<Row>> {
    Ok(query_rows(conn, sql, params)?.into_iter().next())
}

/// `stmt.run(...)`：返回影响的行数。
pub fn run(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> AppResult<usize> {
    Ok(conn.execute(sql, params)?)
}

/// `BEGIN IMMEDIATE` … `COMMIT`，出错时 `ROLLBACK` 再把错误抛出（与 JS 版的写法一致）。
pub fn immediate_transaction<T>(conn: &Connection, body: impl FnOnce(&Connection) -> AppResult<T>) -> AppResult<T> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match body(conn) {
        Ok(value) => {
            conn.execute_batch("COMMIT")?;
            Ok(value)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

/* ── 行对象取值（对应 JS 里对 row.xxx 的各种取法）────────────────────── */

/// `row.col`（缺失或 NULL → None）。
pub fn opt<'a>(row: &'a Row, key: &str) -> Option<&'a Value> {
    row.get(key).filter(|value| !value.is_null())
}

/// `row.col`：NOT NULL 的文本列；缺失时为空串。
pub fn text<'a>(row: &'a Row, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `row.col ?? null`：可空文本列。
pub fn opt_text(row: &Row, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_string)
}

/// `row.col ?? 0`：整数列。
pub fn int(row: &Row, key: &str) -> i64 {
    row.get(key).and_then(Value::as_i64).unwrap_or(0)
}

/// `row.col`：可空整数列。
pub fn opt_int(row: &Row, key: &str) -> Option<i64> {
    row.get(key).and_then(Value::as_i64)
}

/// `Boolean(row.col)`。
pub fn flag(row: &Row, key: &str) -> bool {
    int(row, key) != 0
}

/// 把参数列表转成可绑定给 rusqlite 的值。
pub fn sql_params(values: Vec<rusqlite::types::Value>) -> impl rusqlite::Params {
    rusqlite::params_from_iter(values)
}

/* ── 通用小工具 ──────────────────────────────────────────────────────── */

pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn like_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// `splitTerms`：按空白切分关键词，最多取前 8 个。
pub fn split_terms(value: Option<&str>) -> Vec<String> {
    let raw = value.unwrap_or("");
    raw.split(is_js_whitespace)
        .filter(|term| !term.is_empty())
        .take(8)
        .map(str::to_string)
        .collect()
}

/// 出差天数：含首尾；没有结束日期时按 1 天计。
pub fn trip_days(start_date: &str, end_date: Option<&str>) -> i64 {
    // `Date.parse("YYYY-MM-DDT00:00:00Z")`：非法日期得到 NaN。
    fn day_number(text: &str) -> Option<i64> {
        use chrono::Datelike;
        let date = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
        Some(date.num_days_from_ce() as i64)
    }
    match (day_number(start_date), end_date.and_then(day_number)) {
        (Some(start), Some(end)) if end >= start => end - start + 1,
        _ => 1,
    }
}

/// 可空整数参数：`Some` → 绑定整数，`None` → 绑定 NULL。
pub fn opt_int_param(value: Option<i64>) -> rusqlite::types::Value {
    value.map(rusqlite::types::Value::from).unwrap_or(rusqlite::types::Value::Null)
}

/// 可空文本参数。
pub fn opt_text_param(value: Option<&str>) -> rusqlite::types::Value {
    value
        .map(|text| rusqlite::types::Value::from(text.to_owned()))
        .unwrap_or(rusqlite::types::Value::Null)
}

/* ── 映射 ────────────────────────────────────────────────────────────── */

/// 对应 `mapProject(row, mealRateCents)`。
/// 项目的餐饮补助：(单独设置的餐标报销天数, 采用的天数, 餐补金额)。
/// 未单独设置时，餐标报销天数默认跟随出差天数（含首尾）；显式设为 0 表示不计餐补。
pub fn meal_allowance(
    start_date: &str,
    end_date: Option<&str>,
    custom_meal_days: Option<i64>,
    meal_rate_cents: i64,
) -> (Option<i64>, i64, i64) {
    let days = custom_meal_days.unwrap_or_else(|| trip_days(start_date, end_date));
    (custom_meal_days, days, days * meal_rate_cents)
}

/// 对应 `mapProject(row, mealRateCents)`。
pub fn map_project(row: &Row, meal_rate_cents: i64) -> Value {
    let trip = trip_days(text(row, "start_date"), opt_text(row, "end_date").as_deref());
    let (custom_meal_days, meal_days, meal_cents) = meal_allowance(
        text(row, "start_date"),
        opt_text(row, "end_date").as_deref(),
        opt_int(row, "meal_days"),
        meal_rate_cents,
    );
    let items_total_cents = int(row, "items_total_cents");
    json!({
        "id": text(row, "id"),
        "name": text(row, "name"),
        "startDate": text(row, "start_date"),
        "endDate": opt(row, "end_date"),
        "content": text(row, "content"),
        "status": text(row, "status"),
        "createdAt": text(row, "created_at"),
        "updatedAt": text(row, "updated_at"),
        "itemCount": int(row, "item_count"),
        "itemsTotalCents": items_total_cents,
        "mealDaysCustom": custom_meal_days,
        "mealDays": meal_days,
        "tripDays": trip,
        "mealRateCents": meal_rate_cents,
        "mealCents": meal_cents,
        "totalCents": items_total_cents + meal_cents,
        "missingAmountCount": int(row, "missing_amount_count"),
        "requiredTotal": int(row, "required_total"),
        "requiredDone": int(row, "required_done"),
        "missingRequired": int(row, "missing_required"),
        "readyItems": int(row, "ready_items"),
        "attachmentCount": int(row, "attachment_count"),
    })
}

/// 对应 `mapItem(row)`。
///
/// 注意：JS 中 `search()` 的 SQL 未选择 `reimburse_category_*`、`nights`、`updated_at` 列，
/// `row.xxx` 为 `undefined`，`JSON.stringify` 时会省略这些键；而 `ITEM_SELECT` 选出了这些列
/// （可为 `null`），`JSON.stringify` 会保留它们。因此这里按 `row.contains_key` 决定是否输出。
pub fn map_item(row: &Row) -> Value {
    let mut map = Map::new();
    map.insert("id".to_string(), Value::String(text(row, "id").to_string()));
    map.insert("projectId".to_string(), Value::String(text(row, "project_id").to_string()));
    map.insert("projectName".to_string(), opt(row, "project_name").cloned().unwrap_or(Value::Null));
    map.insert("title".to_string(), Value::String(text(row, "title").to_string()));
    map.insert("categoryId".to_string(), opt(row, "category_id").cloned().unwrap_or(Value::Null));
    map.insert("categoryName".to_string(), opt(row, "category_name").cloned().unwrap_or(Value::Null));
    map.insert("expenseDate".to_string(), Value::String(text(row, "expense_date").to_string()));
    map.insert("amountCents".to_string(), opt(row, "amount_cents").cloned().unwrap_or(Value::Null));
    map.insert("payee".to_string(), Value::String(text(row, "payee").to_string()));
    map.insert("note".to_string(), Value::String(text(row, "note").to_string()));
    map.insert("invoiceNo".to_string(), Value::String(text(row, "invoice_no").to_string()));
    map.insert("reimburseStatus".to_string(), Value::String(text(row, "reimburse_status").to_string()));
    map.insert("deadline".to_string(), opt(row, "deadline").cloned().unwrap_or(Value::Null));
    if let Some(v) = row.get("reimburse_category_id") {
        map.insert("reimburseCategoryId".to_string(), v.clone());
    }
    if let Some(v) = row.get("reimburse_category_name") {
        map.insert("reimburseCategoryName".to_string(), v.clone());
    }
    if let Some(v) = row.get("reimburse_count_mode") {
        map.insert("reimburseCountMode".to_string(), v.clone());
    }
    if let Some(v) = row.get("nights") {
        map.insert("nights".to_string(), v.clone());
    }
    map.insert("createdAt".to_string(), Value::String(text(row, "created_at").to_string()));
    if let Some(v) = row.get("updated_at") {
        map.insert("updatedAt".to_string(), v.clone());
    }
    map.insert("reqRequired".to_string(), Value::from(int(row, "req_required")));
    map.insert("reqDone".to_string(), Value::from(int(row, "req_done")));
    map.insert("attachmentCount".to_string(), Value::from(int(row, "attachment_count")));
    Value::Object(map)
}

/// 对应 `mapAttachment(row)`（不含 data）。
pub fn map_attachment(row: &Row) -> Value {
    json!({
        "id": text(row, "id"),
        "projectId": text(row, "project_id"),
        "itemId": opt(row, "item_id"),
        "credentialTypeId": opt(row, "credential_type_id"),
        "filename": text(row, "filename"),
        "mime": text(row, "mime"),
        "sizeBytes": int(row, "size_bytes"),
        "sha256": text(row, "sha256"),
        "createdAt": text(row, "created_at"),
    })
}

struct HydratedRequirement {
    id: String,
    item_id: String,
    credential_type_id: String,
    credential_name: String,
    required: bool,
    satisfied_manual: bool,
    note: String,
    sort_order: i64,
    attachments: Vec<Value>,
    satisfied: bool,
}

/// 将同一项目下的条目、凭据要求、附件元信息组装成前端直接可用的结构（`hydrateItems`）。
pub fn hydrate_items(item_rows: &[Row], requirement_rows: &[Row], attachment_rows: &[Row]) -> Vec<Value> {
    let mut reqs_by_item: HashMap<String, Vec<HydratedRequirement>> = HashMap::new();
    for row in requirement_rows {
        let list = reqs_by_item.entry(text(row, "item_id").to_string()).or_default();
        list.push(HydratedRequirement {
            id: text(row, "id").to_string(),
            item_id: text(row, "item_id").to_string(),
            credential_type_id: text(row, "credential_type_id").to_string(),
            credential_name: text(row, "credential_type_name").to_string(),
            required: flag(row, "required"),
            satisfied_manual: flag(row, "satisfied_manual"),
            note: text(row, "note").to_string(),
            sort_order: int(row, "sort_order"),
            attachments: Vec::new(),
            satisfied: false,
        });
    }

    let mut atts_by_item: HashMap<String, Vec<Value>> = HashMap::new();
    for row in attachment_rows {
        let Some(item_id) = opt_text(row, "item_id") else {
            continue;
        };
        atts_by_item.entry(item_id).or_default().push(map_attachment(row));
    }

    item_rows
        .iter()
        .map(|row| {
            let item_id = text(row, "id").to_string();
            let mut requirements = reqs_by_item.remove(&item_id).unwrap_or_default();
            let attachments = atts_by_item.remove(&item_id).unwrap_or_default();
            let mut assigned: Vec<String> = Vec::new();
            for requirement in requirements.iter_mut() {
                requirement.attachments = attachments
                    .iter()
                    .filter(|att| {
                        att.get("credentialTypeId").and_then(Value::as_str) == Some(requirement.credential_type_id.as_str())
                    })
                    .cloned()
                    .collect();
                for att in &requirement.attachments {
                    assigned.push(att["id"].as_str().unwrap_or_default().to_string());
                }
                requirement.satisfied = requirement.satisfied_manual || !requirement.attachments.is_empty();
            }
            let other_attachments: Vec<Value> = attachments
                .into_iter()
                .filter(|att| !assigned.iter().any(|id| att["id"].as_str() == Some(id.as_str())))
                .collect();
            let ready = requirements.iter().filter(|req| req.required).all(|req| req.satisfied);

            let mut value = map_item(row);
            let object = value.as_object_mut().expect("map_item 返回对象");
            object.insert(
                "requirements".to_string(),
                Value::Array(
                    requirements
                        .iter()
                        .map(|req| {
                            json!({
                                "id": req.id,
                                "itemId": req.item_id,
                                "credentialTypeId": req.credential_type_id,
                                "credentialName": req.credential_name,
                                "required": req.required,
                                "satisfiedManual": req.satisfied_manual,
                                "note": req.note,
                                "sortOrder": req.sort_order,
                                "attachments": req.attachments,
                                "satisfied": req.satisfied,
                            })
                        })
                        .collect(),
                ),
            );
            object.insert("otherAttachments".to_string(), Value::Array(other_attachments));
            object.insert("ready".to_string(), Value::Bool(ready));
            value
        })
        .collect()
}

/* ── Repo ────────────────────────────────────────────────────────────── */

/// 数据访问层：持有数据库连接、备份目录与附件大小上限（对应 `createRepo(db, options)`）。
pub struct Repo {
    conn: Connection,
    db_path: PathBuf,
    backup_dir: PathBuf,
    max_upload_bytes: i64,
}

/// 类别模板里的一条凭据要求。
#[derive(Debug, Clone)]
pub struct TemplateRequirement {
    pub credential_type_id: String,
    /// 数据库里的原始值（1 = 必需，0 = 可选）。
    pub required: i64,
}

/// 规范化后的一条凭据要求。
#[derive(Debug, Clone)]
pub struct NormalizedRequirement {
    pub credential_type_id: String,
    pub required: bool,
}

impl Repo {
    pub fn new(conn: Connection, db_path: PathBuf, backup_dir: PathBuf, max_upload_bytes: i64) -> Self {
        Self {
            conn,
            db_path,
            backup_dir,
            max_upload_bytes,
        }
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn backup_dir(&self) -> &Path {
        &self.backup_dir
    }

    pub fn max_upload_bytes(&self) -> i64 {
        self.max_upload_bytes
    }

    /// 全局每天餐标（分）；缺省或数据异常时回退到默认 100 元。
    fn read_meal_rate_cents(&self) -> i64 {
        let stored = query_row(
            &self.conn,
            "SELECT value FROM app_settings WHERE key = 'meal_rate_cents'",
            [],
        )
        .ok()
        .flatten()
        .and_then(|row| opt_text(&row, "value"));
        // `Number(row?.value)`：没有行或不是数字时为 NaN。
        let cents = js_number(stored.as_deref());
        let is_safe_integer = cents.is_finite() && cents.fract() == 0.0 && cents.abs() <= 9_007_199_254_740_991.0;
        if is_safe_integer && cents >= 0.0 {
            cents as i64
        } else {
            DEFAULT_MEAL_RATE_CENTS
        }
    }

    /// 类别模板（`templateRequirements`）。
    fn template_requirements(&self, category_id: Option<&str>) -> AppResult<Vec<TemplateRequirement>> {
        let Some(category_id) = category_id else {
            return Ok(Vec::new());
        };
        let rows = query_rows(
            &self.conn,
            "SELECT credential_type_id, required FROM category_requirements WHERE category_id = ? ORDER BY sort_order, rowid",
            [category_id],
        )?;
        Ok(rows
            .iter()
            .map(|row| TemplateRequirement {
                credential_type_id: text(row, "credential_type_id").to_string(),
                required: int(row, "required"),
            })
            .collect())
    }

    fn find_builtin_reimburse_id(&self, id: &str) -> AppResult<Option<String>> {
        Ok(query_row(&self.conn, "SELECT id FROM reimburse_categories WHERE id = ?", [id])?
            .and_then(|row| opt_text(&row, "id")))
    }

    /// 按类别 + 标题/商户关键词猜测报销分类；找不到时返回 None（未分类）。
    fn auto_reimburse_category_id(&self, category_id: Option<&str>, haystack: &str) -> AppResult<Option<String>> {
        let contains_any = |needles: &[&str]| needles.iter().any(|needle| haystack.contains(needle));
        if contains_any(&["行李", "托运"]) {
            return self.find_builtin_reimburse_id("rc_luggage");
        }
        if contains_any(&["退票", "改签", "保险"]) {
            return self.find_builtin_reimburse_id("rc_insurance");
        }
        let category_name = match category_id {
            Some(category_id) => {
                query_row(&self.conn, "SELECT name FROM categories WHERE id = ?", [category_id])?
                    .and_then(|row| opt_text(&row, "name"))
                    .unwrap_or_default()
            }
            None => String::new(),
        };
        if category_name == "打车" {
            return self.find_builtin_reimburse_id("rc_city");
        }
        if category_name == "住宿" {
            return self.find_builtin_reimburse_id("rc_hotel");
        }
        if category_name == "火车/飞机" {
            return if contains_any(&["飞机", "航班", "机票", "航空"]) {
                self.find_builtin_reimburse_id("rc_flight")
            } else {
                self.find_builtin_reimburse_id("rc_train_boat")
            };
        }
        Ok(None)
    }

    /// 未传（None）时按类别+关键词自动归类；显式传 null/'' 表示清除分类。
    fn resolve_reimburse_category_id(
        &self,
        value: Option<&Value>,
        category_id: Option<&str>,
        haystack: &str,
    ) -> AppResult<Option<String>> {
        let Some(value) = value else {
            return self.auto_reimburse_category_id(category_id, haystack);
        };
        if value.is_null() || value.as_str() == Some("") {
            return Ok(None);
        }
        let id = js_to_string(value);
        if query_row(&self.conn, "SELECT id FROM reimburse_categories WHERE id = ?", [&id])?.is_none() {
            return Err(bad_request("报销分类不存在"));
        }
        Ok(Some(id))
    }

    /// 解析前端传入的凭据要求：按 id 取已有类型，或按名称取/建类型。
    fn resolve_credential_type(&self, entry: &Value) -> AppResult<String> {
        // `entry = {}` 的默认值：非对象入参按空对象处理。
        if let Some(type_id) = entry.as_object().and_then(|object| opt(object, "credential_type_id")) {
            let type_id = js_to_string(type_id);
            let existing = query_row(&self.conn, "SELECT id, name FROM credential_types WHERE id = ?", [&type_id])?;
            let Some(existing) = existing else {
                return Err(bad_request("凭据类型不存在"));
            };
            return Ok(text(&existing, "id").to_string());
        }
        let name = required_text(
            entry.get("name").unwrap_or(&Value::Null),
            "凭据名称",
            60,
        )?;
        if let Some(existing) = query_row(
            &self.conn,
            "SELECT id FROM credential_types WHERE name = ? COLLATE NOCASE",
            [&name],
        )? {
            return Ok(text(&existing, "id").to_string());
        }
        let id = new_id();
        let next = query_row(
            &self.conn,
            "SELECT COALESCE(MAX(sort_order), 0) + 1 AS next FROM credential_types",
            [],
        )?
        .map(|row| int(&row, "next"))
        .unwrap_or(0);
        run(
            &self.conn,
            "INSERT INTO credential_types (id, name, builtin, sort_order, created_at) VALUES (?, ?, 0, ?, ?)",
            params![id, name, next, now_iso()],
        )?;
        Ok(id)
    }

    /// 把前端传入的凭据要求规范化（按类型去重，必需优先）。
    fn normalize_requirements(&self, entries: &[Value]) -> AppResult<Vec<NormalizedRequirement>> {
        // 按类型去重，必需优先；保持首次出现的顺序。
        let mut seen: Vec<(String, bool)> = Vec::new();
        for entry in entries {
            let type_id = self.resolve_credential_type(entry)?;
            let required = parse_boolean_flag(entry.get("required").unwrap_or(&Value::Null), true);
            match seen.iter_mut().find(|(id, _)| id == &type_id) {
                Some((_, current)) => *current = *current || required,
                None => seen.push((type_id, required)),
            }
        }
        Ok(seen
            .into_iter()
            .map(|(credential_type_id, required)| NormalizedRequirement {
                credential_type_id,
                required,
            })
            .collect())
    }

    /// 天数：可空；填写时必须是 1-999 的整数（`parseNights`）。
    fn parse_nights(&self, value: &Value) -> AppResult<Option<i64>> {
        if value.is_null() || value.as_str() == Some("") {
            return Ok(None);
        }
        let number = js_to_number(value);
        if number.is_finite() && number.fract() == 0.0 && (1.0..=999.0).contains(&number) {
            Ok(Some(number as i64))
        } else {
            Err(bad_request("天数应为 1-999 的整数"))
        }
    }

    /// 餐标报销天数：可空（跟随出差天数）；填写时必须是 0-3650 的整数，0 表示不计餐补（`parseMealDays`）。
    fn parse_meal_days(&self, value: &Value) -> AppResult<Option<i64>> {
        if value.is_null() || value.as_str() == Some("") {
            return Ok(None);
        }
        let number = js_to_number(value);
        if number.is_finite() && number.fract() == 0.0 && (0.0..=3650.0).contains(&number) {
            Ok(Some(number as i64))
        } else {
            Err(bad_request("餐标报销天数应为 0-3650 的整数"))
        }
    }

    /// 报销分类列表（含每个分类下的条目使用数），对应 `listReimburseCategories()`。
    /// 报销分类的汇总（B2）与 bootstrap、条目校验都会用到，所以放在公共部分。
    pub fn list_reimburse_categories(&self) -> AppResult<Vec<Value>> {
        let rows = query_rows(
            &self.conn,
            "SELECT rc.id, rc.name, rc.count_mode, rc.sort_order, rc.builtin,
                (SELECT COUNT(*) FROM items i WHERE i.reimburse_category_id = rc.id) AS item_usage
         FROM reimburse_categories rc
         ORDER BY rc.sort_order ASC, rc.created_at ASC, rc.rowid ASC",
            [],
        )?;
        Ok(rows
            .iter()
            .map(|row| {
                json!({
                    "id": text(row, "id"),
                    "name": text(row, "name"),
                    "countMode": text(row, "count_mode"),
                    "sortOrder": int(row, "sort_order"),
                    "builtin": flag(row, "builtin"),
                    "usage": int(row, "item_usage"),
                })
            })
            .collect())
    }

    /// 备份：`VACUUM INTO` 生成完整独立的单文件副本，保留最近 10 份。
    pub fn backup(&self, label: &str) -> AppResult<BackupEntry> {
        backup_database(&self.conn, &self.backup_dir, label)
    }

    /// 距离最近一次备份超过 24 小时才自动备份；返回 None 表示这次不需要。
    pub fn maybe_auto_backup(&self) -> AppResult<Option<BackupEntry>> {
        let backups = list_backup_files(&self.backup_dir);
        if let Some(newest) = backups.first() {
            let elapsed = std::time::SystemTime::now()
                .duration_since(newest.mtime)
                .map(|since| since.as_millis() as i64)
                .unwrap_or(0);
            if elapsed < 24 * 3600 * 1000 {
                return Ok(None);
            }
        }
        self.backup("auto").map(Some)
    }

    pub fn list_backups(&self) -> Vec<BackupEntry> {
        list_backup_files(&self.backup_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pairs: &[(&str, Value)]) -> Row {
        pairs.iter().map(|(key, value)| (key.to_string(), value.clone())).collect()
    }

    #[test]
    fn trip_days_includes_both_ends() {
        assert_eq!(trip_days("2026-11-10", Some("2026-11-12")), 3);
        assert_eq!(trip_days("2026-11-10", None), 1);
        assert_eq!(trip_days("2026-11-10", Some("2026-11-10")), 1);
        assert_eq!(trip_days("2026-11-12", Some("2026-11-10")), 1);
        assert_eq!(trip_days("bad-date", Some("2026-11-10")), 1);
        assert_eq!(trip_days("2026-02-27", Some("2026-03-02")), 4);
    }

    #[test]
    fn terms_and_like_escape() {
        assert_eq!(split_terms(Some("  发票   行程单 ")), vec!["发票".to_string(), "行程单".to_string()]);
        assert_eq!(split_terms(Some("a\u{3000}b")), vec!["a".to_string(), "b".to_string()]);
        assert_eq!(split_terms(None), Vec::<String>::new());
        assert_eq!(split_terms(Some("1 2 3 4 5 6 7 8 9 10")).len(), 8);
        assert_eq!(like_escape("50%_a\\b"), "50\\%\\_a\\\\b");
    }

    #[test]
    fn map_project_computes_meal_allowance() {
        let project = map_project(
            &row(&[
                ("id", json!("p1")),
                ("name", json!("出差")),
                ("start_date", json!("2026-11-10")),
                ("end_date", json!("2026-11-12")),
                ("content", json!("")),
                ("status", json!("active")),
                ("meal_days", Value::Null),
                ("created_at", json!("t")),
                ("updated_at", json!("t")),
                ("items_total_cents", json!(12345)),
                ("item_count", json!(2)),
            ]),
            10000,
        );
        assert_eq!(project["tripDays"], 3);
        assert_eq!(project["mealDaysCustom"], Value::Null);
        assert_eq!(project["mealDays"], 3);
        assert_eq!(project["mealCents"], 30000);
        assert_eq!(project["totalCents"], 42345);
        assert_eq!(project["missingAmountCount"], 0);
        // 字段顺序与 Node 版对象字面量一致。
        let keys: Vec<&str> = project.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys[..5], ["id", "name", "startDate", "endDate", "content"]);
        assert_eq!(keys[keys.len() - 1], "attachmentCount");

        let zero = map_project(&row(&[("start_date", json!("2026-11-10")), ("meal_days", json!(0))]), 10000);
        assert_eq!(zero["mealDays"], 0);
        assert_eq!(zero["mealCents"], 0);
    }

    #[test]
    fn hydrate_items_assigns_attachments_and_ready_state() {
        let items = vec![row(&[
            ("id", json!("i1")),
            ("project_id", json!("p1")),
            ("title", json!("打车")),
            ("category_id", Value::Null),
            ("category_name", Value::Null),
            ("expense_date", json!("2026-11-10")),
            ("amount_cents", json!(1000)),
            ("payee", json!("")),
            ("note", json!("")),
            ("invoice_no", json!("")),
            ("reimburse_status", json!("pending")),
            ("deadline", Value::Null),
            ("reimburse_category_id", Value::Null),
            ("reimburse_category_name", Value::Null),
            ("reimburse_count_mode", Value::Null),
            ("nights", Value::Null),
            ("created_at", json!("t")),
            ("updated_at", json!("t")),
            ("req_required", json!(2)),
            ("req_done", json!(1)),
            ("attachment_count", json!(1)),
        ])];
        let requirements = vec![
            row(&[
                ("id", json!("r1")),
                ("item_id", json!("i1")),
                ("credential_type_id", json!("ct_invoice")),
                ("credential_type_name", json!("发票")),
                ("required", json!(1)),
                ("satisfied_manual", json!(0)),
                ("note", json!("")),
                ("sort_order", json!(0)),
            ]),
            row(&[
                ("id", json!("r2")),
                ("item_id", json!("i1")),
                ("credential_type_id", json!("ct_other")),
                ("credential_type_name", json!("其他凭据")),
                ("required", json!(1)),
                ("satisfied_manual", json!(1)),
                ("note", json!("")),
                ("sort_order", json!(1)),
            ]),
        ];
        let attachments = vec![
            row(&[
                ("id", json!("a1")),
                ("project_id", json!("p1")),
                ("item_id", json!("i1")),
                ("credential_type_id", json!("ct_invoice")),
                ("filename", json!("a.jpg")),
                ("mime", json!("image/jpeg")),
                ("size_bytes", json!(10)),
                ("sha256", json!("x")),
                ("created_at", json!("t")),
            ]),
            // 项目级附件（item_id 为空）不参与装配。
            row(&[
                ("id", json!("a0")),
                ("project_id", json!("p1")),
                ("item_id", Value::Null),
                ("credential_type_id", Value::Null),
                ("filename", json!("b.jpg")),
                ("mime", json!("image/jpeg")),
                ("size_bytes", json!(10)),
                ("sha256", json!("x")),
                ("created_at", json!("t")),
            ]),
        ];

        let hydrated = hydrate_items(&items, &requirements, &attachments);
        assert_eq!(hydrated.len(), 1);
        let item = &hydrated[0];
        assert_eq!(item["ready"], Value::Bool(true));
        let requirement_keys: Vec<&str> = item["requirements"][0].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(requirement_keys, ["id", "itemId", "credentialTypeId", "credentialName", "required", "satisfiedManual", "note", "sortOrder", "attachments", "satisfied"]);
        assert_eq!(item["requirements"][0]["attachments"][0]["id"], "a1");
        assert_eq!(item["requirements"][0]["satisfied"], Value::Bool(true));
        assert_eq!(item["requirements"][1]["satisfiedManual"], Value::Bool(true));
        assert_eq!(item["otherAttachments"], Value::Array(vec![]));

        // 必需凭据没有附件也没手工标记时：未齐备。
        let hydrated = hydrate_items(&items, &requirements, &[]);
        assert_eq!(hydrated[0]["ready"], Value::Bool(false));
        assert_eq!(hydrated[0]["requirements"][0]["satisfied"], Value::Bool(false));
    }

    #[test]
    fn meal_rate_falls_back_to_default_when_setting_is_invalid() {
        let dir = std::env::temp_dir().join(format!("invoice-repo-rate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("invoice-manager.db");
        let conn = crate::db::open_database(&db_path).unwrap();
        let repo = Repo::new(conn, db_path.clone(), dir.join("backups"), 1024);
        assert_eq!(repo.read_meal_rate_cents(), 10000);
        repo.conn().execute_batch("UPDATE app_settings SET value = 'abc' WHERE key = 'meal_rate_cents'").unwrap();
        assert_eq!(repo.read_meal_rate_cents(), 10000);
        repo.conn().execute_batch("UPDATE app_settings SET value = '8850' WHERE key = 'meal_rate_cents'").unwrap();
        assert_eq!(repo.read_meal_rate_cents(), 8850);
        repo.conn().execute_batch("DELETE FROM app_settings").unwrap();
        assert_eq!(repo.read_meal_rate_cents(), 10000);
        drop(repo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sort_orders_match_node_table() {
        assert_eq!(sort_order("date_desc"), "i.expense_date DESC, i.created_at DESC");
        assert_eq!(sort_order("unknown"), sort_order("date_desc"));
        assert_eq!(sort_order("newest"), "i.created_at DESC");
    }
}
