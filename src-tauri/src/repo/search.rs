//! 搜索与导出（buildSearchWhere / search / exportRows）。对应 Node 版 `src/repo.mjs` 第 1003–1120 行。

use std::collections::HashMap;

use super::*;

use crate::validate::{one_of, parse_date_value, parse_limit, parse_offset};

/// 搜索筛选条件，对应 `api.mjs` 的 `queryFilters(query)`：值全部是字符串，未提供即 None。
#[derive(Debug, Clone, Default)]
pub struct SearchFilters {
    pub q: Option<String>,
    pub project_id: Option<String>,
    pub category_id: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub evidence: Option<String>,
    pub reimburse_status: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<String>,
    pub offset: Option<String>,
}

impl SearchFilters {
    /// 从 URL 查询串的键值对构造（同一个键出现多次时取第一个，与 `URLSearchParams.get` 一致）；
    /// 空字符串按“未提供”处理（JS 里是 `query.get(x) || undefined`，只有 `q` 例外地保留空串）。
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut first: HashMap<String, String> = HashMap::new();
        for (key, value) in pairs {
            first.entry(key).or_insert(value);
        }
        let non_empty_key = |map: &mut HashMap<String, String>, key: &str| {
            map.remove(key).filter(|value| !value.is_empty())
        };
        Self {
            q: first.remove("q"),
            project_id: non_empty_key(&mut first, "project_id"),
            category_id: non_empty_key(&mut first, "category_id"),
            from: non_empty_key(&mut first, "from"),
            to: non_empty_key(&mut first, "to"),
            evidence: non_empty_key(&mut first, "evidence"),
            reimburse_status: non_empty_key(&mut first, "reimburse_status"),
            sort: non_empty_key(&mut first, "sort"),
            limit: non_empty_key(&mut first, "limit"),
            offset: non_empty_key(&mut first, "offset"),
        }
    }
}

/// JS 的真假值判断（`if (filters.xxx)`）：None 或空字符串都算未提供。
fn non_empty(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|s| !s.is_empty())
}

/// 对应 `missingRequirementExistsSql(itemIdExpr)`：判断条目是否存在未满足的必需凭据。
pub(crate) fn missing_requirement_exists_sql(item_id_expr: &str) -> String {
    format!(
        "EXISTS (
      SELECT 1 FROM item_requirements r WHERE r.item_id = {item_id_expr} AND r.required = 1 AND r.satisfied_manual = 0
        AND NOT EXISTS (
          SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
        )
    )"
    )
}

/// 对应 `buildSearchWhere(filters = {})`。
fn build_search_where(
    filters: &SearchFilters,
) -> AppResult<(Vec<String>, Vec<rusqlite::types::Value>)> {
    let mut where_clauses: Vec<String> = Vec::new();
    let mut params: Vec<rusqlite::types::Value> = Vec::new();

    for term in split_terms(filters.q.as_deref()) {
        let like = format!("%{}%", like_escape(&term));
        where_clauses.push(
            "(
        i.title LIKE ? ESCAPE '\\' OR i.payee LIKE ? ESCAPE '\\' OR i.note LIKE ? ESCAPE '\\'
        OR i.invoice_no LIKE ? ESCAPE '\\' OR p.name LIKE ? ESCAPE '\\' OR p.content LIKE ? ESCAPE '\\'
        OR c.name LIKE ? ESCAPE '\\'
      )"
            .to_string(),
        );
        for _ in 0..7 {
            params.push(rusqlite::types::Value::from(like.clone()));
        }
    }

    if let Some(project_id) = non_empty(&filters.project_id) {
        where_clauses.push("i.project_id = ?".to_string());
        params.push(rusqlite::types::Value::from(project_id.to_string()));
    }
    if let Some(category_id) = non_empty(&filters.category_id) {
        where_clauses.push("i.category_id = ?".to_string());
        params.push(rusqlite::types::Value::from(category_id.to_string()));
    }

    let from = non_empty(&filters.from);
    if let Some(from_str) = from {
        let parsed = parse_date_value(&Value::String(from_str.to_string()), "开始日期", false)?;
        where_clauses.push("i.expense_date >= ?".to_string());
        params.push(opt_text_param(parsed.as_deref()));
    }

    let to = non_empty(&filters.to);
    if let Some(to_str) = to {
        let parsed = parse_date_value(&Value::String(to_str.to_string()), "结束日期", false)?;
        where_clauses.push("i.expense_date <= ?".to_string());
        params.push(opt_text_param(parsed.as_deref()));
    }

    // 与 JS 版一致：对原始 from / to 字符串做字典序比较。
    if let (Some(from_str), Some(to_str)) = (from, to) {
        if from_str > to_str {
            return Err(bad_request("日期区间不合法：开始日期晚于结束日期"));
        }
    }

    if let Some(status) = non_empty(&filters.reimburse_status).filter(|s| *s != "all") {
        let valid = one_of(&Value::String(status.to_string()), &ITEM_STATUSES, "报销状态", None)?;
        where_clauses.push("i.reimburse_status = ?".to_string());
        params.push(rusqlite::types::Value::from(valid));
    }

    let evidence = non_empty(&filters.evidence)
        .filter(|s| *s != "all")
        .unwrap_or("all");
    if !EVIDENCE_FILTERS.contains(&evidence) {
        return Err(bad_request("凭据状态筛选不合法"));
    }
    if evidence == "missing" {
        where_clauses.push(missing_requirement_exists_sql("i.id"));
    } else if evidence == "complete" {
        where_clauses.push(format!("NOT {}", missing_requirement_exists_sql("i.id")));
    }

    Ok((where_clauses, params))
}

impl Repo {
    /// 对应 `search(filters = {})`。
    pub fn search(&self, filters: &SearchFilters) -> AppResult<Value> {
        let (where_clauses, params) = build_search_where(filters)?;
        let where_sql = if where_clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", where_clauses.join(" AND "))
        };
        let from_sql = format!(
            "
      FROM items i
      JOIN projects p ON p.id = i.project_id
      LEFT JOIN categories c ON c.id = i.category_id
      {where_sql}
    "
        );

        let sort_sql = sort_order(filters.sort.as_deref().unwrap_or("date_desc"));
        let limit = parse_limit(filters.limit.as_deref(), 500, 100);
        let offset = parse_offset(filters.offset.as_deref());

        let rows_sql = format!(
            "SELECT i.id, i.project_id, p.name AS project_name, p.start_date AS project_start_date,
                p.end_date AS project_end_date, i.title, i.category_id, c.name AS category_name,
                i.expense_date, i.amount_cents, i.payee, i.note, i.invoice_no, i.reimburse_status, i.deadline,
                i.created_at,
                (SELECT COUNT(*) FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1) AS req_required,
                (SELECT COUNT(*) FROM item_requirements r WHERE r.item_id = i.id AND r.required = 1
                   AND (r.satisfied_manual = 1 OR EXISTS (
                     SELECT 1 FROM attachments a WHERE a.item_id = r.item_id AND a.credential_type_id = r.credential_type_id
                   ))) AS req_done,
                (SELECT group_concat(ct2.name, '、') FROM item_requirements r2
                   JOIN credential_types ct2 ON ct2.id = r2.credential_type_id
                   WHERE r2.item_id = i.id AND r2.required = 1 AND r2.satisfied_manual = 0
                     AND NOT EXISTS (
                       SELECT 1 FROM attachments a2 WHERE a2.item_id = r2.item_id AND a2.credential_type_id = r2.credential_type_id
                     )) AS missing_names
         {from_sql}
         ORDER BY {sort_sql}, i.rowid DESC
         LIMIT ? OFFSET ?"
        );
        let mut row_params = params.clone();
        row_params.push(rusqlite::types::Value::from(limit));
        row_params.push(rusqlite::types::Value::from(offset));
        let rows = query_rows(self.conn(), &rows_sql, sql_params(row_params))?;

        let summary_sql = format!(
            "SELECT COUNT(*) AS total, COALESCE(SUM(i.amount_cents), 0) AS total_cents {from_sql}"
        );
        let summary = query_row(self.conn(), &summary_sql, sql_params(params))?;
        let total = summary.as_ref().map(|row| int(row, "total")).unwrap_or(0);
        let total_amount_cents = summary
            .as_ref()
            .map(|row| int(row, "total_cents"))
            .unwrap_or(0);

        let mapped_rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut item = map_item(row);
                let object = item.as_object_mut().expect("map_item 返回对象");
                object.insert(
                    "projectStartDate".to_string(),
                    opt(row, "project_start_date").cloned().unwrap_or(Value::Null),
                );
                object.insert(
                    "projectEndDate".to_string(),
                    opt(row, "project_end_date").cloned().unwrap_or(Value::Null),
                );
                // group_concat 在没有匹配行时返回 NULL，映射为空数组。
                let missing_names: Vec<Value> = opt_text(row, "missing_names")
                    .filter(|names| !names.is_empty())
                    .map(|names| {
                        names
                            .split('、')
                            .map(|name| Value::String(name.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                object.insert("missingNames".to_string(), Value::Array(missing_names));
                item
            })
            .collect();

        Ok(json!({
            "total": total,
            "totalAmountCents": total_amount_cents,
            "limit": limit,
            "offset": offset,
            "rows": mapped_rows,
        }))
    }

    /// 对应 `exportRows(filters = {})`。
    pub fn export_rows(&self, filters: &SearchFilters) -> AppResult<Vec<Value>> {
        let mut export_filters = filters.clone();
        export_filters.limit = Some("5000".to_string());
        export_filters.offset = Some("0".to_string());
        export_filters.sort = Some(non_empty(&filters.sort).unwrap_or("date_desc").to_string());
        let mut result = self.search(&export_filters)?;
        let rows = result
            .get_mut("rows")
            .and_then(Value::as_array_mut)
            .map(std::mem::take)
            .unwrap_or_default();
        Ok(rows)
    }
}
