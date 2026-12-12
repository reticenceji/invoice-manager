//! 路由层：把 REST 风格请求分发到数据层与宿主服务。对应 Node 版 `src/api.mjs`。
//!
//! 路由表、状态码、错误码、错误文案以及返回 JSON 的字段名与顺序都与 Node 版保持一致。
//! 原 HTTP 层中与二进制下载 / 导出直接写响应流相关的路由，改为独立的导出 / 保存方法，
//! 通过 `HostServices` 弹出系统“另存为”对话框并写入本地文件。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use chrono::Utc;
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde_json::{Map, Value, json};
use url::Url;

use crate::config::{
    Config, local_date_string, read_config_file, resolve_from_home, resolve_path, system_time_iso,
    write_config_file,
};
use crate::csv::{build_csv, build_reimburse_summary_csv, csv_filename};
use crate::error::{AppError, AppResult, bad_request, invalid_json, not_found, payload_too_large};
use crate::host::{FileFilter, HostServices};
use crate::jscompat::{is_js_whitespace, js_to_string, js_trim, js_truthy, utf16_len, utf16_slice};
use crate::pdf_export::build_project_pdf;
use crate::repo::Repo;
use crate::repo::attachment::AttachmentInput;
use crate::repo::search::SearchFilters;
use crate::validate::normalize_filename;

/// 一条路由的成功响应：状态码 + JSON（对应旧的 `sendJson(res, status, result)`）。
#[derive(Debug, Clone)]
pub struct ApiResponse {
    pub status: u16,
    pub body: Value,
}

/// 路由执行上下文（对应 Node 版 `createApi({ repo, config, version, pickDirectory })`）。
pub struct ApiContext<'a> {
    pub repo: &'a Repo,
    pub config: &'a Config,
    pub version: &'static str,
    pub host: &'a dyn HostServices,
    pub started_at: Instant,
}

/* ── 路径与参数工具 ────────────────────────────────────────────────────── */

/// 对应 `decodeParam(value)`：`decodeURIComponent` 语义，非法编码时退回原串。
fn decode_param(value: &str) -> String {
    match percent_decode_str(value).decode_utf8() {
        Ok(decoded) => decoded.into_owned(),
        Err(_) => value.to_string(),
    }
}

/// 解析 path 与查询串，返回 `(去掉末尾斜杠的 pathname, URLSearchParams 键值对)`。
fn parse_path_and_query(path: &str) -> (String, Vec<(String, String)>) {
    let normalized = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let parsed = Url::parse(&format!("http://localhost{normalized}"));
    let (raw_path, pairs) = match parsed {
        Ok(url) => (
            url.path().to_string(),
            url.query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect(),
        ),
        Err(_) => {
            let (p, q) = normalized.split_once('?').unwrap_or((&normalized, ""));
            let pairs = url::form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            (p.to_string(), pairs)
        }
    };
    let trimmed = raw_path.trim_end_matches('/');
    let pathname = if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    };
    (pathname, pairs)
}

/// 对应 `URLSearchParams.get(key) || undefined`：同键取第一个，空串按未提供处理。
fn query_get_non_empty<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

/// 对应 `readJsonBody`：无请求体视为空对象 `{}`；非 JSON 对象返回 400 `invalid_json`。
fn read_json_body(body: Option<Value>) -> AppResult<Value> {
    match body {
        None => Ok(Value::Object(Map::new())),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(_) => Err(invalid_json()),
    }
}

/// 对应 JS 对象展开 `{ ok: true, ...obj }`，保持 `ok` 在首位及后续字段顺序。
fn merge_ok(value: Value) -> Value {
    let mut map = Map::new();
    map.insert("ok".to_string(), Value::Bool(true));
    if let Value::Object(entries) = value {
        for (k, v) in entries {
            map.insert(k, v);
        }
    }
    Value::Object(map)
}

/// 对应 `config.homeDir || path.dirname(config.configFile)`。
fn effective_home_dir(config: &Config) -> PathBuf {
    if !config.home_dir.as_os_str().is_empty() {
        config.home_dir.clone()
    } else {
        config
            .config_file
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf()
    }
}

/// 对应 `pdfExportBaseName(projectName)`：去掉 Windows 非法字符、合并空白、去掉末尾点/空格并截断 80。
fn pdf_export_base_name(project_name: Option<&str>) -> String {
    let base = match project_name {
        Some(name) if !name.is_empty() => name,
        _ => "项目",
    };
    // 替换 `[\\/:*?"<>|\u0000-\u001f]` 为 `_`
    let replaced: String = base
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                || (c as u32) <= 0x1F
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    // 合并连续 JS 空白 `\s+` 为单个空格
    let mut collapsed = String::with_capacity(replaced.len());
    let mut in_ws = false;
    for c in replaced.chars() {
        if is_js_whitespace(c) {
            if !in_ws {
                collapsed.push(' ');
                in_ws = true;
            }
        } else {
            collapsed.push(c);
            in_ws = false;
        }
    }
    // 去掉末尾的 `.` 和空格，再 trim，再按 UTF-16 截断 80
    let trimmed = js_trim(collapsed.trim_end_matches(['.', ' ']));
    let sliced = utf16_slice(trimmed, 0, 80);
    if sliced.is_empty() {
        "项目".to_string()
    } else {
        sliced
    }
}

/// 对应 `pdfExportFilename(projectName)`。
fn pdf_export_filename(project_name: Option<&str>) -> String {
    format!(
        "{}-报销材料-{}.pdf",
        pdf_export_base_name(project_name),
        local_date_string(None).replace('-', "")
    )
}

/// 对应 `GET /api/projects/:id/reimburse-summary.csv` 里的导出文件名。
fn reimburse_summary_csv_filename(project_name: Option<&str>) -> String {
    format!(
        "{}-报销汇总-{}.csv",
        pdf_export_base_name(project_name),
        local_date_string(None).replace('-', "")
    )
}

/* ── 数据目录设置（对应 saveDataDirSetting）───────────────────────────── */

/// 保存数据目录设置：校验目录可写，可选先复制当前数据库，再原子写入 config.json。
fn save_data_dir_setting(config: &Config, repo: &Repo, body: &Value) -> AppResult<Value> {
    let raw_string = match body.get("dataDir") {
        None | Some(Value::Null) => String::new(),
        Some(value) => js_to_string(value),
    };
    let raw = js_trim(&raw_string);
    if raw.is_empty() {
        return Err(bad_request("数据目录不能为空"));
    }
    if utf16_len(raw) > 240 {
        return Err(bad_request("数据目录太长，请控制在 240 个字符以内"));
    }
    if raw.chars().any(|c| (c as u32) <= 0x1F) {
        return Err(bad_request("数据目录包含非法字符"));
    }

    let home_dir = effective_home_dir(config);
    let resolved = resolve_from_home(raw, &home_dir);
    let resolved_str = resolved.to_string_lossy().into_owned();
    if utf16_len(&resolved_str) > 240 {
        return Err(bad_request("解析后的数据目录路径太长"));
    }

    let existed_as_file = fs::metadata(&resolved)
        .map(|meta| !meta.is_dir())
        .unwrap_or(false);
    if existed_as_file {
        return Err(bad_request("目标路径已存在且不是目录"));
    }

    if let Err(err) = fs::create_dir_all(&resolved).and_then(|()| {
        let probe = resolved.join(format!(
            ".invoice-write-test-{}-{}",
            std::process::id(),
            Utc::now().timestamp_millis()
        ));
        fs::write(&probe, "ok")?;
        let _ = fs::remove_file(&probe);
        Ok(())
    }) {
        return Err(bad_request(format!("目标目录不可写：{err}")));
    }

    let target_db = resolved.join("invoice-manager.db");
    let mut target_has_database = false;
    match fs::metadata(&target_db) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(bad_request("目标目录里的 invoice-manager.db 不是文件"));
            }
            target_has_database = true;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(bad_request(format!("检查目标目录失败：{err}")));
        }
    }

    let same_as_current = resolve_path(&config.data_dir) == resolved;
    let copy_current = body.get("copyCurrent").is_some_and(js_truthy);
    let mut copied = false;
    if copy_current && !target_has_database && !same_as_current {
        let target_db_str = target_db.to_string_lossy().into_owned();
        repo.conn()
            .execute("VACUUM INTO ?1", [&target_db_str])
            .map_err(|err| bad_request(format!("复制当前数据失败：{err}")))?;
        copied = true;
    }

    let saved = write_config_file(&json!({ "dataDir": raw }), &config.config_file)
        .map_err(|err| bad_request(format!("写入配置文件失败：{err}")))?;

    Ok(json!({
        "ok": true,
        "savedDataDir": raw,
        "resolvedDataDir": resolved_str,
        "currentDataDir": config.data_dir.to_string_lossy(),
        "targetHasDatabase": target_has_database,
        "sameAsCurrent": same_as_current,
        "copied": copied,
        "restartRequired": true,
        "envDataDir": config.env_data_dir,
        "configFile": config.config_file.to_string_lossy(),
        "config": saved,
    }))
}

/* ── 路由表定义（与 src/api.mjs 逐条对应）──────────────────────────────── */

type RouteHandler =
    fn(&ApiContext<'_>, &[String], &[(String, String)], Option<Value>) -> AppResult<Value>;

struct RouteEntry {
    method: &'static str,
    pattern: Regex,
    status: u16,
    handler: RouteHandler,
}

fn routes() -> &'static [RouteEntry] {
    static ROUTES: OnceLock<Vec<RouteEntry>> = OnceLock::new();
    ROUTES.get_or_init(|| {
        let r = |method: &'static str, pattern: &str, status: u16, handler: RouteHandler| {
            RouteEntry {
                method,
                pattern: Regex::new(pattern).expect("路由正则必须合法"),
                status,
                handler,
            }
        };
        vec![
            r("GET", r"^/api/bootstrap$", 200, handle_bootstrap),
            r("GET", r"^/api/projects$", 200, handle_list_projects),
            r("POST", r"^/api/projects$", 201, handle_create_project),
            r("GET", r"^/api/projects/([^/]+)$", 200, handle_get_project),
            r("PATCH", r"^/api/projects/([^/]+)$", 200, handle_update_project),
            r("DELETE", r"^/api/projects/([^/]+)$", 200, handle_delete_project),
            r("POST", r"^/api/projects/([^/]+)/items$", 201, handle_create_item),
            r("PATCH", r"^/api/items/([^/]+)$", 200, handle_update_item),
            r("DELETE", r"^/api/items/([^/]+)$", 200, handle_delete_item),
            r("POST", r"^/api/projects/([^/]+)/bulk-status$", 200, handle_bulk_status),
            r("POST", r"^/api/items/([^/]+)/requirements$", 201, handle_add_requirement),
            r("PATCH", r"^/api/requirements/([^/]+)$", 200, handle_update_requirement),
            r("DELETE", r"^/api/requirements/([^/]+)$", 200, handle_delete_requirement),
            r("DELETE", r"^/api/attachments/([^/]+)$", 200, handle_delete_attachment),
            r("GET", r"^/api/search$", 200, handle_search),
            r("GET", r"^/api/dashboard$", 200, handle_dashboard),
            r("GET", r"^/api/projects/([^/]+)/reimburse-summary$", 200, handle_reimburse_summary),
            r("POST", r"^/api/projects/([^/]+)/auto-classify$", 200, handle_auto_classify),
            r("POST", r"^/api/reimburse-categories$", 201, handle_create_reimburse_category),
            r("PATCH", r"^/api/reimburse-categories/([^/]+)$", 200, handle_update_reimburse_category),
            r("DELETE", r"^/api/reimburse-categories/([^/]+)$", 200, handle_delete_reimburse_category),
            r("POST", r"^/api/backup$", 200, handle_backup),
            r("PUT", r"^/api/settings/data-dir$", 200, handle_settings_data_dir),
            r("PUT", r"^/api/settings/meal$", 200, handle_settings_meal),
            r("POST", r"^/api/pick-directory$", 200, handle_pick_directory),
            r("POST", r"^/api/open-config-dir$", 200, handle_open_config_dir),
            r("POST", r"^/api/open-data-dir$", 200, handle_open_data_dir),
            r("POST", r"^/api/credential-types$", 201, handle_create_credential_type),
            r("PATCH", r"^/api/credential-types/([^/]+)$", 200, handle_update_credential_type),
            r("DELETE", r"^/api/credential-types/([^/]+)$", 200, handle_delete_credential_type),
            r("POST", r"^/api/categories$", 201, handle_create_category),
            r("DELETE", r"^/api/categories/([^/]+)$", 200, handle_delete_category),
            r("PUT", r"^/api/categories/([^/]+)/requirements$", 200, handle_set_category_requirements),
        ]
    })
}

/* ── 各路由处理器 ──────────────────────────────────────────────────────── */

/// `GET /api/bootstrap`
fn handle_bootstrap(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    let file_config = read_config_file(&ctx.config.config_file);
    let raw = file_config
        .get("dataDir")
        .and_then(Value::as_str)
        .map(str::to_string);
    let home_dir = effective_home_dir(ctx.config);
    let configured_resolved = resolve_from_home(raw.as_deref().unwrap_or("data"), &home_dir);

    let mut map = Map::new();
    map.insert("ok".to_string(), Value::Bool(true));
    map.insert("version".to_string(), Value::String(ctx.version.to_string()));
    if let Value::Object(bootstrap) = ctx.repo.get_bootstrap()? {
        for (k, v) in bootstrap {
            map.insert(k, v);
        }
    }
    map.insert(
        "dataDirConfigured".to_string(),
        Value::Bool(ctx.config.data_dir_configured),
    );
    map.insert(
        "configFile".to_string(),
        Value::String(ctx.config.config_file.to_string_lossy().into_owned()),
    );
    map.insert(
        "homeDir".to_string(),
        Value::String(home_dir.to_string_lossy().into_owned()),
    );
    map.insert(
        "envDataDir".to_string(),
        match &ctx.config.env_data_dir {
            Some(v) => Value::String(v.clone()),
            None => Value::Null,
        },
    );
    map.insert(
        "configuredDataDir".to_string(),
        match raw {
            Some(v) => Value::String(v),
            None => Value::Null,
        },
    );
    map.insert(
        "configuredResolvedDataDir".to_string(),
        Value::String(configured_resolved.to_string_lossy().into_owned()),
    );
    map.insert(
        "activeDataDir".to_string(),
        Value::String(ctx.config.data_dir.to_string_lossy().into_owned()),
    );
    Ok(Value::Object(map))
}

/// `GET /api/projects`
fn handle_list_projects(
    ctx: &ApiContext<'_>,
    _params: &[String],
    query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    let projects = ctx.repo.list_projects(
        query_get_non_empty(query, "status"),
        query_get_non_empty(query, "q"),
    )?;
    Ok(json!({ "projects": projects }))
}

/// `POST /api/projects`
fn handle_create_project(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({ "project": ctx.repo.create_project(&body)? }))
}

/// `GET /api/projects/:id`
fn handle_get_project(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    let project = ctx
        .repo
        .get_project(&params[0])?
        .ok_or_else(|| not_found("项目不存在"))?;
    Ok(json!({ "project": project }))
}

/// `PATCH /api/projects/:id`
fn handle_update_project(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({ "project": ctx.repo.update_project(&params[0], &body)? }))
}

/// `DELETE /api/projects/:id`
fn handle_delete_project(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.delete_project(&params[0])?))
}

/// `POST /api/projects/:id/items`
fn handle_create_item(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({ "item": ctx.repo.create_item(&params[0], &body)? }))
}

/// `PATCH /api/items/:id`
fn handle_update_item(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({ "item": ctx.repo.update_item(&params[0], &body)? }))
}

/// `DELETE /api/items/:id`
fn handle_delete_item(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.delete_item(&params[0])?))
}

/// `POST /api/projects/:id/bulk-status`
fn handle_bulk_status(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    let status = body.get("status").and_then(Value::as_str).unwrap_or("");
    Ok(merge_ok(ctx.repo.bulk_update_item_status(&params[0], status)?))
}

/// `POST /api/items/:id/requirements`
fn handle_add_requirement(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    let result = ctx.repo.add_requirement(&params[0], &body)?;
    Ok(json!({
        "ok": true,
        "requirement": result.get("requirement").cloned().unwrap_or(Value::Null),
        "item": result.get("item").cloned().unwrap_or(Value::Null),
    }))
}

/// `PATCH /api/requirements/:id`
fn handle_update_requirement(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(merge_ok(ctx.repo.update_requirement(&params[0], &body)?))
}

/// `DELETE /api/requirements/:id`
fn handle_delete_requirement(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.delete_requirement(&params[0])?))
}

/// `DELETE /api/attachments/:id`
fn handle_delete_attachment(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.delete_attachment(&params[0])?))
}

/// `GET /api/search`
fn handle_search(
    ctx: &ApiContext<'_>,
    _params: &[String],
    query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    let filters = SearchFilters::from_pairs(query.iter().cloned());
    ctx.repo.search(&filters)
}

/// `GET /api/dashboard`
fn handle_dashboard(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    ctx.repo.dashboard()
}

/// `GET /api/projects/:id/reimburse-summary`
fn handle_reimburse_summary(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.reimburse_summary(&params[0])?))
}

/// `POST /api/projects/:id/auto-classify`
fn handle_auto_classify(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.auto_classify_project_items(&params[0])?))
}

/// `POST /api/reimburse-categories`
fn handle_create_reimburse_category(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({
        "ok": true,
        "reimburseCategory": ctx.repo.create_reimburse_category(&body)?,
    }))
}

/// `PATCH /api/reimburse-categories/:id`
fn handle_update_reimburse_category(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({
        "ok": true,
        "reimburseCategory": ctx.repo.update_reimburse_category(&params[0], &body)?,
    }))
}

/// `DELETE /api/reimburse-categories/:id`
fn handle_delete_reimburse_category(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.delete_reimburse_category(&params[0])?))
}

/// `POST /api/backup`
fn handle_backup(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    let backup = ctx.repo.backup("manual")?;
    let backups: Vec<Value> = ctx
        .repo
        .list_backups()
        .into_iter()
        .map(|entry| {
            json!({
                "name": entry.name.unwrap_or_default(),
                "sizeBytes": entry.size_bytes,
                "mtime": system_time_iso(entry.mtime),
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "backup": {
            "file": backup.file.to_string_lossy(),
            "sizeBytes": backup.size_bytes,
            "mtime": system_time_iso(backup.mtime),
        },
        "backups": backups,
    }))
}

/// `PUT /api/settings/data-dir`
fn handle_settings_data_dir(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    save_data_dir_setting(ctx.config, ctx.repo, &body)
}

/// `PUT /api/settings/meal`
fn handle_settings_meal(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    let meal_rate = body.get("meal_rate").unwrap_or(&Value::Null);
    Ok(json!({
        "ok": true,
        "settings": ctx.repo.update_meal_rate(meal_rate)?,
    }))
}

/// `POST /api/pick-directory`
fn handle_pick_directory(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    let home_dir = effective_home_dir(ctx.config);
    let is_directory = |candidate: &Path| {
        !candidate.as_os_str().is_empty() && fs::metadata(candidate).is_ok_and(|m| m.is_dir())
    };

    let mut initial_dir = if is_directory(&ctx.config.data_dir) {
        ctx.config.data_dir.clone()
    } else {
        home_dir.clone()
    };
    if let Some(requested) = body.get("initialDir").and_then(Value::as_str) {
        let trimmed = js_trim(requested);
        if !trimmed.is_empty() {
            let resolved = resolve_from_home(trimmed, &home_dir);
            if is_directory(&resolved) {
                initial_dir = resolved;
            }
        }
    }

    let selected = ctx
        .host
        .pick_directory(Some(&initial_dir), "发票报销管家：选择数据保存目录")?;
    match selected {
        Some(path) => Ok(json!({
            "ok": true,
            "path": resolve_path(&path).to_string_lossy(),
            "canceled": false,
        })),
        None => Ok(json!({
            "ok": true,
            "path": Value::Null,
            "canceled": true,
        })),
    }
}

/// `POST /api/open-config-dir`（全平台通过 `HostServices::open_path` 打开）。
fn handle_open_config_dir(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    let dir = ctx
        .config
        .config_file
        .parent()
        .unwrap_or_else(|| Path::new(""));
    ctx.host
        .open_path(dir)
        .map_err(|_| bad_request(format!("无法打开目录，请手动打开：{}", dir.display())))?;
    Ok(json!({
        "ok": true,
        "path": ctx.config.config_file.to_string_lossy(),
    }))
}

/// `POST /api/open-data-dir`（全平台通过 `HostServices::open_path` 打开）。
fn handle_open_data_dir(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    ctx.host.open_path(&ctx.config.data_dir).map_err(|_| {
        bad_request(format!(
            "无法打开目录，请手动打开：{}",
            ctx.config.data_dir.display()
        ))
    })?;
    Ok(json!({
        "ok": true,
        "path": ctx.config.data_dir.to_string_lossy(),
    }))
}

/// `POST /api/credential-types`
fn handle_create_credential_type(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({
        "ok": true,
        "credentialType": ctx.repo.create_credential_type(&body)?,
    }))
}

/// `PATCH /api/credential-types/:id`
fn handle_update_credential_type(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({
        "ok": true,
        "credentialType": ctx.repo.update_credential_type(&params[0], &body)?,
    }))
}

/// `DELETE /api/credential-types/:id`
fn handle_delete_credential_type(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.delete_credential_type(&params[0])?))
}

/// `POST /api/categories`
fn handle_create_category(
    ctx: &ApiContext<'_>,
    _params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    Ok(json!({
        "ok": true,
        "category": ctx.repo.create_category(&body)?,
    }))
}

/// `DELETE /api/categories/:id`
fn handle_delete_category(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    _body: Option<Value>,
) -> AppResult<Value> {
    Ok(merge_ok(ctx.repo.delete_category(&params[0])?))
}

/// `PUT /api/categories/:id/requirements`
fn handle_set_category_requirements(
    ctx: &ApiContext<'_>,
    params: &[String],
    _query: &[(String, String)],
    body: Option<Value>,
) -> AppResult<Value> {
    let body = read_json_body(body)?;
    let entries = body
        .get("requirements")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    Ok(json!({
        "ok": true,
        "category": ctx.repo.set_category_requirements(&params[0], entries)?,
    }))
}

/* ── ApiContext 公开方法 ───────────────────────────────────────────────── */

impl ApiContext<'_> {
    /// 对应 `createApi(...).handle(...)`：method + path（可带查询串）+ JSON body。
    pub fn handle(&self, method: &str, path: &str, body: Option<Value>) -> AppResult<ApiResponse> {
        let (pathname, query) = parse_path_and_query(path);
        let list = routes();
        for entry in list {
            if entry.method != method {
                continue;
            }
            if let Some(captures) = entry.pattern.captures(&pathname) {
                let params: Vec<String> = captures
                    .iter()
                    .skip(1)
                    .map(|m| decode_param(m.map_or("", |v| v.as_str())))
                    .collect();
                let result = (entry.handler)(self, &params, &query, body)?;
                return Ok(ApiResponse {
                    status: entry.status,
                    body: result,
                });
            }
        }
        // 路径存在但方法不对时给出 405，便于排查。
        if list.iter().any(|entry| entry.pattern.is_match(&pathname)) {
            return Err(AppError::new("不支持的请求方法", 405, "method_not_allowed"));
        }
        Err(not_found("接口不存在"))
    }

    /// 附件上传（原始字节）：`path` 是 `/api/projects/<id>/attachments` 或
    /// `/api/items/<id>/attachments?credential_type_id=…`。
    pub fn upload_attachment(
        &self,
        path: &str,
        filename: &str,
        mime: &str,
        data: Vec<u8>,
    ) -> AppResult<ApiResponse> {
        static PROJECT_RE: OnceLock<Regex> = OnceLock::new();
        static ITEM_RE: OnceLock<Regex> = OnceLock::new();
        let project_re =
            PROJECT_RE.get_or_init(|| Regex::new(r"^/api/projects/([^/]+)/attachments$").unwrap());
        let item_re =
            ITEM_RE.get_or_init(|| Regex::new(r"^/api/items/([^/]+)/attachments$").unwrap());

        let (pathname, query) = parse_path_and_query(path);
        let project_match = project_re.captures(&pathname);
        let item_match = item_re.captures(&pathname);
        if project_match.is_none() && item_match.is_none() {
            return Err(not_found("接口不存在"));
        }

        // 对应 readRawBody：先判空，再判大小上限。
        if data.is_empty() {
            return Err(AppError::new("附件内容为空", 400, "empty_attachment"));
        }
        let max_bytes = self.config.max_upload_bytes();
        if (data.len() as i64) > max_bytes {
            let max_mb = ((max_bytes as f64) / 1024.0 / 1024.0).round() as i64;
            return Err(payload_too_large(format!("请求内容超过限制（{max_mb}MB）")));
        }

        let effective_filename = if filename.is_empty() {
            "附件".to_string()
        } else {
            filename.to_string()
        };

        if let Some(captures) = project_match {
            let project_id = decode_param(&captures[1]);
            let attachment = self.repo.add_attachment(&AttachmentInput {
                project_id: Some(project_id),
                item_id: None,
                credential_type_id: None,
                filename: effective_filename,
                mime: mime.to_string(),
                data,
            })?;
            return Ok(ApiResponse {
                status: 201,
                body: json!({ "ok": true, "attachment": attachment }),
            });
        }

        let captures = item_match.expect("前面已确认至少命中一条上传路由");
        let item_id = decode_param(&captures[1]);
        let credential_type_id = query_get_non_empty(&query, "credential_type_id").map(str::to_string);
        let attachment = self.repo.add_attachment(&AttachmentInput {
            project_id: None,
            item_id: Some(item_id.clone()),
            credential_type_id,
            filename: effective_filename,
            mime: mime.to_string(),
            data,
        })?;
        let item = self.repo.get_item_detail(&item_id)?;
        Ok(ApiResponse {
            status: 201,
            body: json!({
                "ok": true,
                "attachment": attachment,
                "item": item,
            }),
        })
    }

    /// 导出筛选结果 CSV（对应 `GET /api/export.csv`）。
    pub fn export_csv(&self, query: &str) -> AppResult<Value> {
        let pairs: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let filters = SearchFilters::from_pairs(pairs);
        let rows = self.repo.export_rows(&filters)?;
        let csv = build_csv(&rows);
        let default_name = csv_filename(None);
        let filters_dialog = [FileFilter::new("CSV", &["csv"])];
        let Some(target) = self.host.save_file(&default_name, &filters_dialog)? else {
            return Ok(json!({ "canceled": true }));
        };
        fs::write(&target, csv.as_bytes())?;
        Ok(json!({ "path": target.to_string_lossy() }))
    }

    /// 导出项目的报销分类汇总 CSV（对应 `GET /api/projects/:id/reimburse-summary.csv`）。
    pub fn export_reimburse_summary_csv(&self, project_id: &str) -> AppResult<Value> {
        let summary = self.repo.reimburse_summary(project_id)?;
        let csv = build_reimburse_summary_csv(&summary);
        let default_name = reimburse_summary_csv_filename(summary.get("projectName").and_then(Value::as_str));
        let filters_dialog = [FileFilter::new("CSV", &["csv"])];
        let Some(target) = self.host.save_file(&default_name, &filters_dialog)? else {
            return Ok(json!({ "canceled": true }));
        };
        fs::write(&target, csv.as_bytes())?;
        Ok(json!({ "path": target.to_string_lossy() }))
    }

    /// 合并项目材料为 PDF（对应 `GET /api/projects/:id/export.pdf`）。
    pub fn export_project_pdf(&self, project_id: &str) -> AppResult<Value> {
        let (project, materials) = self.repo.list_project_materials(project_id)?;
        let project_name = project.get("name").and_then(Value::as_str).unwrap_or("");
        let pdf = build_project_pdf(project_name, &materials, None)?;
        let default_name = pdf_export_filename(project.get("name").and_then(Value::as_str));
        let filters_dialog = [FileFilter::new("PDF", &["pdf"])];
        let Some(target) = self.host.save_file(&default_name, &filters_dialog)? else {
            return Ok(json!({ "canceled": true }));
        };
        fs::write(&target, &pdf.bytes)?;
        Ok(json!({
            "path": target.to_string_lossy(),
            "pageCount": pdf.page_count,
            "skipped": pdf.skipped,
            "skippedCount": pdf.skipped.len(),
        }))
    }

    /// 保存附件原文件（对应旧版下载附件）。
    pub fn save_attachment(&self, id: &str, filename: &str) -> AppResult<Value> {
        let attachment = self
            .repo
            .get_attachment(id)?
            .ok_or_else(|| not_found("附件不存在"))?;
        let default_name = normalize_filename(&Value::String(filename.to_string()), attachment.filename());
        let Some(target) = self.host.save_file(&default_name, &[])? else {
            return Ok(json!({ "canceled": true }));
        };
        fs::write(&target, &attachment.data)?;
        Ok(json!({ "path": target.to_string_lossy() }))
    }
}
