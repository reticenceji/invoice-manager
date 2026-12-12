//! API 对拍：用 Node 原实现录制的基准重放同一套请求，逐项比对响应。
//!
//! 基准 `fixtures/parity_api.json` 由改造期间的临时脚本用 Node 版（v1.5.0，commit 95cdc88）
//! 通过真实的 HTTP 接口录制，共 148 步，覆盖：项目的增删改查与校验错误、条目、凭据要求、
//! 附件上传下载、搜索筛选与排序、概览、报销汇总与一键归类、报销分类 / 类别 / 凭据类型管理、
//! 餐标、批量状态、备份、导出 CSV / PDF、数据目录设置，以及路由层的 404 / 405。
//!
//! 为了让两次运行可比，两边做同样的归一化：
//! - UUID 按首次出现的顺序记为 `<id:N>`；
//! - ISO 时间戳记为 `<ts>`，当前月份记为 `<month:current>`；
//! - 相对“今天”的日期记为 `<date:+N>` / `<date:-N>`（重放时代入重放当天的日期）；
//! - 临时目录记为 `<tmp>`，备份文件名记为 `<backup:标签>`；
//! - 路径分隔符统一成 `/`：基准是在 Linux 上录制的，Windows 上同一个路径显示为 `\`；
//! - 与 SQLite 版本有关的文件大小（`dbSizeBytes`、备份条目的 `sizeBytes`）记为 `<size>`。
//!
//! 有一处有意偏离基准：2.0.1 起“概览”的待报销金额、本月支出计入了餐饮补助，
//! 对拍时跳过这几个汇总字段（见 `common::dashboard_delta`），其余字段仍须一致。
//!
//! Node 版经过 HTTP 较慢，相邻创建的记录时间戳不会落在同一毫秒；重放时每步前稍作停顿，
//! 保证依赖 `created_at` 的排序结果一致。

mod common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDate};
use invoice_manager::config::Config;
use invoice_manager::error::{AppError, AppResult};
use invoice_manager::host::{FileFilter, HostServices};
use invoice_manager::router::ApiContext;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const FIXTURE: &str = include_str!("fixtures/parity_api.json");

/* ── 归一化（与录制脚本 tmp/parity/record.mjs 的规则逐条对应）──────────── */

fn uuid_regex() -> &'static regex::Regex {
    static REGEX: OnceLock<regex::Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        regex::Regex::new(r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap()
    })
}

fn iso_regex() -> &'static regex::Regex {
    static REGEX: OnceLock<regex::Regex> = OnceLock::new();
    REGEX.get_or_init(|| regex::Regex::new(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z").unwrap())
}

fn backup_regex() -> &'static regex::Regex {
    static REGEX: OnceLock<regex::Regex> = OnceLock::new();
    REGEX.get_or_init(|| regex::Regex::new(r"(manual|auto|migrate)-\d{8}-\d{6}(-\d+)?\.db").unwrap())
}

/// 整串就是一个备份文件名时，返回它的标签（manual / auto / migrate）。
fn backup_label(value: &str) -> Option<&str> {
    ["manual", "auto", "migrate"]
        .into_iter()
        .find(|label| backup_regex().find_at(value, 0).is_some_and(|found| found.as_str() == value) && value.starts_with(label))
}

struct Normalizer {
    /// (真实 id, 占位符)，按首次出现的顺序。
    order: Vec<(String, String)>,
    /// 真实 id → 占位符。
    index: HashMap<String, String>,
    /// 占位符 → 真实 id（请求重放时反向替换用）。
    placeholders: HashMap<String, String>,
    /// 日期字面量 → `<date:…>`（含 YYYYMMDD 形式）。
    dates: Vec<(String, String)>,
    tmp: String,
    month: String,
}

fn local_date_offset(days: i64) -> NaiveDate {
    let today = Local::now().date_naive();
    if days >= 0 {
        today + chrono::Days::new(days as u64)
    } else {
        today - chrono::Days::new((-days) as u64)
    }
}

impl Normalizer {
    fn new(tmp: &Path, offsets: &[i64]) -> Self {
        let mut dates = Vec::new();
        for &days in offsets {
            let literal = local_date_offset(days).format("%Y-%m-%d").to_string();
            let placeholder = format!("<date:{}{}>", if days >= 0 { "+" } else { "" }, days);
            dates.push((literal.clone(), placeholder.clone()));
            dates.push((literal.replace('-', ""), placeholder));
        }
        Self {
            order: Vec::new(),
            index: HashMap::new(),
            placeholders: HashMap::new(),
            dates,
            tmp: tmp.to_string_lossy().into_owned(),
            month: local_date_offset(0).format("%Y-%m").to_string(),
        }
    }

    fn placeholder_for(&mut self, id: &str) -> String {
        if let Some(known) = self.index.get(id) {
            return known.clone();
        }
        let placeholder = format!("<id:{}>", self.order.len() + 1);
        self.order.push((id.to_string(), placeholder.clone()));
        self.index.insert(id.to_string(), placeholder.clone());
        self.placeholders.insert(placeholder.clone(), id.to_string());
        placeholder
    }

    fn string(&mut self, value: &str) -> String {
        if value.len() == 36 && uuid_regex().is_match(value) {
            return self.placeholder_for(&value.to_ascii_lowercase());
        }
        if value.len() == 24 && iso_regex().is_match(value) {
            return "<ts>".to_string();
        }
        if let Some(label) = backup_label(value) {
            return format!("<backup:{label}>");
        }
        if let Some((_, placeholder)) = self.dates.iter().find(|(literal, _)| literal == value) {
            return placeholder.clone();
        }
        // 概览里的“本月”：只做整串精确匹配，避免误伤固定的历史日期。
        if value == self.month {
            return "<month:current>".to_string();
        }
        if !value.contains('-') && !value.contains(self.tmp.as_str()) && !value.contains('/') && !value.contains('\\') {
            return value.to_string();
        }
        // 先处理备份文件名：它里面的日期部分随后才会被替换成 <date:…>。
        let mut out = backup_regex()
            .replace_all(value, |captures: &regex::Captures<'_>| format!("<backup:{}>", &captures[1]))
            .into_owned();
        for (real, placeholder) in self.order.clone() {
            out = out.replace(&real, &placeholder);
        }
        for (literal, placeholder) in &self.dates {
            out = out.replace(literal, placeholder);
        }
        if out.contains(self.tmp.as_str()) {
            out = out.replace(&self.tmp, "<tmp>");
        }
        // Windows 的路径分隔符是 `\`，基准里是 `/`；只影响路径显示，比较时统一。
        out = out.replace('\\', "/");
        // 长字符串里第一次出现的 UUID 也要登记（按出现顺序），然后统一替换。
        let fresh: Vec<String> = uuid_regex()
            .find_iter(&out)
            .map(|found| found.as_str().to_ascii_lowercase())
            .collect();
        for id in fresh {
            self.placeholder_for(&id);
        }
        for (real, placeholder) in self.order.clone() {
            out = out.replace(&real, &placeholder);
        }
        iso_regex().replace_all(&out, "<ts>").into_owned()
    }

    fn value(&mut self, value: &Value) -> Value {
        match value {
            Value::Null => Value::Null,
            Value::String(text) => Value::String(self.string(text)),
            Value::Number(_) | Value::Bool(_) => value.clone(),
            Value::Array(items) => Value::Array(items.iter().map(|item| self.value(item)).collect()),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, item)| {
                        let replaced = if key == "dbSizeBytes" {
                            Value::String("<size>".to_string())
                        } else {
                            self.value(item)
                        };
                        (key.clone(), replaced)
                    })
                    .collect(),
            ),
        }
    }

    /// 备份条目：`sizeBytes` 与 SQLite 版本有关，也归一化掉。
    fn backup_entry(&mut self, entry: &Value) -> Value {
        match entry {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, item)| {
                        let replaced = if key == "sizeBytes" {
                            Value::String("<size>".to_string())
                        } else {
                            self.value(item)
                        };
                        (key.clone(), replaced)
                    })
                    .collect(),
            ),
            other => self.value(other),
        }
    }

    /// 整个响应：先按通用规则处理，再单独处理 `backup` / `backups`（与录制脚本的顺序一致）。
    fn response(&mut self, value: &Value) -> Value {
        let mut out = self.value(value);
        if let (Some(out_map), Some(raw_map)) = (out.as_object_mut(), value.as_object()) {
            if let Some(backup) = raw_map.get("backup") {
                out_map.insert("backup".to_string(), self.backup_entry(backup));
            }
            if let Some(Value::Array(backups)) = raw_map.get("backups") {
                let normalized: Vec<Value> = backups.iter().map(|entry| self.backup_entry(entry)).collect();
                out_map.insert("backups".to_string(), Value::Array(normalized));
            }
        }
        out
    }

    /// 请求重放：把基准里的占位符换成本次运行的真实值。
    fn substitute(&self, text: &str) -> String {
        let mut out = text.to_string();
        for (placeholder, real) in &self.placeholders {
            out = out.replace(placeholder.as_str(), real);
        }
        for (literal, placeholder) in &self.dates {
            out = out.replace(placeholder.as_str(), literal);
        }
        out = out.replace("<month:current>", &self.month);
        out.replace("<tmp>", &self.tmp)
    }

    fn substitute_value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.substitute(text)),
            Value::Array(items) => Value::Array(items.iter().map(|item| self.substitute_value(item)).collect()),
            Value::Object(map) => Value::Object(
                map.iter().map(|(key, item)| (key.clone(), self.substitute_value(item))).collect(),
            ),
            other => other.clone(),
        }
    }
}

/* ── 对拍用的宿主：不弹真实对话框，位置都落在临时目录里 ───────────────── */

struct MockHost {
    root: PathBuf,
}

impl HostServices for MockHost {
    fn pick_directory(&self, _initial_dir: Option<&Path>, _title: &str) -> AppResult<Option<PathBuf>> {
        let picked = self.root.join("picked-dir");
        let _ = fs::create_dir_all(&picked);
        Ok(Some(picked))
    }

    fn open_path(&self, _path: &Path) -> AppResult<()> {
        Ok(())
    }

    fn save_file(&self, default_name: &str, _filters: &[FileFilter]) -> AppResult<Option<PathBuf>> {
        let dir = self.root.join("saved");
        let _ = fs::create_dir_all(&dir);
        let safe: String = default_name
            .chars()
            .map(|c| if r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
            .collect();
        Ok(Some(dir.join(if safe.is_empty() { "export" } else { &safe })))
    }
}

fn error_response(err: AppError) -> (u16, Value) {
    let status = err.status;
    (status, json!({ "error": { "code": err.code, "message": err.message } }))
}

/// 与 JS 的 `encodeURIComponent` 等价的编码（只保留 `A-Z a-z 0-9 - _ . ! ~ * ' ( )`）。
fn encode_uri_component(value: &str) -> String {
    const NON_UNRESERVED: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    percent_encoding::utf8_percent_encode(value, NON_UNRESERVED).to_string()
}

fn text_of(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn preview(value: &Value) -> String {
    let text = value.to_string();
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > 300 {
        format!("{}…", chars[..300].iter().collect::<String>())
    } else {
        text
    }
}

/// 找到第一处不一致的位置，便于定位问题。
fn first_diff(path: &str, expected: &Value, actual: &Value) -> String {
    match (expected, actual) {
        (Value::Object(left), Value::Object(right)) => {
            for (key, left_value) in left {
                match right.get(key) {
                    None => return format!("{path}/{key}：Rust 结果缺少该字段（Node：{}）", preview(left_value)),
                    Some(right_value) if left_value != right_value => {
                        return first_diff(&format!("{path}/{key}"), left_value, right_value)
                    }
                    Some(_) => {}
                }
            }
            for key in right.keys() {
                if !left.contains_key(key) {
                    return format!("{path}/{key}：Rust 结果多出该字段（{}）", preview(&right[key]));
                }
            }
            format!("{path}：两边的对象无法逐键对齐")
        }
        (Value::Array(left), Value::Array(right)) => {
            if left.len() != right.len() {
                return format!("{path}：数组长度 Node {} / Rust {}", left.len(), right.len());
            }
            for (index, (left_value, right_value)) in left.iter().zip(right).enumerate() {
                if left_value != right_value {
                    return first_diff(&format!("{path}[{index}]"), left_value, right_value);
                }
            }
            format!("{path}：两边的数组无法逐项对齐")
        }
        _ => format!("{path}：Node {} / Rust {}", preview(expected), preview(actual)),
    }
}

/// 比较一步的 JSON 结果。“概览”是有意改动过的接口（2.0.1 起计入餐饮补助），
/// 比较前去掉变动的汇总字段，见 `common::dashboard_delta`。
fn compare_step(
    name: &str,
    path: &str,
    index: usize,
    expected_status: u16,
    status: u16,
    expected: &Value,
    mut actual: Value,
) -> Option<String> {
    let mut expected = expected.clone();
    if path == "/api/dashboard" {
        common::dashboard_delta::without_changed_dashboard_fields(&mut expected);
        common::dashboard_delta::without_changed_dashboard_fields(&mut actual);
    }
    compare_json(name, index, expected_status, status, &expected, &actual)
}

fn compare_json(name: &str, index: usize, expected_status: u16, status: u16, expected: &Value, actual: &Value) -> Option<String> {
    if status == expected_status && expected == actual {
        return None;
    }
    Some(format!(
        "第 {index} 步「{name}」：HTTP 状态 {status}（Node 为 {expected_status}）；{}",
        first_diff("", expected, actual)
    ))
}


fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|list| list.iter().map(|item| item.as_str().unwrap_or_default().to_string()).collect())
        .unwrap_or_default()
}

#[test]
fn rust_api_matches_the_node_recording() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("基准文件应为合法 JSON");
    let steps = fixture["steps"].as_array().expect("steps 应为数组");

    // 基准里用到哪些相对日期，就登记哪些。
    let mut offsets: Vec<i64> = Vec::new();
    for found in regex::Regex::new(r"<date:([+-]?\d+)>").unwrap().captures_iter(FIXTURE) {
        let days: i64 = found[1].parse().unwrap();
        if !offsets.contains(&days) {
            offsets.push(days);
        }
    }
    offsets.sort();

    let t = common::TempDb::default("parity");
    let config = Config {
        home_dir: t.dir.clone(),
        config_file: t.dir.join("config.json"),
        data_dir: t.dir.clone(),
        db_path: t.db_path.clone(),
        backup_dir: t.dir.join("backups"),
        auto_backup: false,
        max_upload_mb: 50.0,
        env_data_dir: None,
        data_dir_configured: true,
        configured_data_dir: None,
    };
    let host = MockHost { root: t.dir.clone() };
    let ctx = ApiContext {
        repo: t.repo(),
        config: &config,
        version: "test",
        host: &host,
        started_at: Instant::now(),
    };
    let mut normalizer = Normalizer::new(&t.dir, &offsets);

    let mut problems = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let name = text_of(&step["name"]);
        let method = text_of(&step["method"]);
        let kind = text_of(&step["kind"]);
        let expected_status = step["status"].as_u64().unwrap_or(0) as u16;
        // 与 Node 版一样：相邻创建的记录时间戳不同，依赖 created_at 的排序才一致。
        std::thread::sleep(Duration::from_millis(2));

        let path = normalizer.substitute(text_of(&step["path"]));
        let body = if step["body"].is_null() {
            None
        } else {
            Some(normalizer.substitute_value(&step["body"]))
        };
        let problem = match kind {
            "json" => {
                let result = if !step["upload"].is_null() {
                    // 附件上传：录制时文件名经 X-Filename 头传递，这里直接给出解码后的原名。
                    let upload = &step["upload"];
                    let data = common::decode_base64(text_of(&upload["bytesB64"]));
                    ctx.upload_attachment(&path, text_of(&upload["filename"]), text_of(&upload["mime"]), data)
                        .map(|response| (response.status, response.body))
                } else if path.starts_with("/api/projects/") && path.ends_with("/export.pdf") {
                    // PDF 导出的错误路径：Node 版由 HTTP 层返回 JSON，这里走路由层的导出入口。
                    let project_id = path.trim_start_matches("/api/projects/").trim_end_matches("/export.pdf");
                    ctx.export_project_pdf(project_id).map(|value| (200u16, value))
                } else {
                    ctx.handle(method, &path, body).map(|response| (response.status, response.body))
                };
                match result {
                    Ok((status, value)) => {
                        let actual = normalizer.response(&value);
                        compare_step(name, &path, index, expected_status, status, &step["json"], actual)
                    }
                    Err(err) => {
                        let (status, value) = error_response(err);
                        let actual = normalizer.response(&value);
                        compare_step(name, &path, index, expected_status, status, &step["json"], actual)
                    }
                }
            }
            "csv" => {
                let saved_path = if path.ends_with("/reimburse-summary.csv") {
                    let project_id = path.trim_start_matches("/api/projects/").trim_end_matches("/reimburse-summary.csv");
                    ctx.export_reimburse_summary_csv(project_id)
                } else {
                    let query = path.split_once('?').map(|(_, query)| query).unwrap_or_default();
                    ctx.export_csv(query)
                }
                .map(|value| PathBuf::from(text_of(&value["path"])));
                match saved_path {
                    Ok(saved) => {
                        let text = fs::read_to_string(&saved).unwrap_or_default();
                        let actual = normalizer.string(text.trim_start_matches('\u{FEFF}'));
                        if expected_status == 200 && actual == text_of(&step["text"]) {
                            None
                        } else {
                            Some(format!(
                                "第 {index} 步「{name}」：CSV 内容不一致。\n===== Node =====\n{}\n===== Rust =====\n{}",
                                text_of(&step["text"]),
                                actual
                            ))
                        }
                    }
                    Err(err) => Some(format!("第 {index} 步「{name}」：导出 CSV 失败：{}", err.message)),
                }
            }
            "attachment" => {
                let id = path.rsplit('/').next().unwrap_or_default();
                match t.repo().get_attachment(id) {
                    Ok(Some(attachment)) => {
                        let digest = sha256_hex(&attachment.data);
                        if expected_status == 200
                            && digest == text_of(&step["sha256"])
                            && attachment.mime() == text_of(&step["contentType"])
                        {
                            None
                        } else {
                            Some(format!(
                                "第 {index} 步「{name}」：附件不一致（状态 {expected_status}；sha256 {} / {}；mime {} / {}）",
                                digest,
                                text_of(&step["sha256"]),
                                attachment.mime(),
                                text_of(&step["contentType"])
                            ))
                        }
                    }
                    Ok(None) if expected_status == 404 => None,
                    Ok(None) => Some(format!("第 {index} 步「{name}」：附件不存在，但基准期望它存在")),
                    Err(err) => Some(format!("第 {index} 步「{name}」：读取附件失败：{}", err.message)),
                }
            }
            "pdf" => {
                let project_id = path.trim_start_matches("/api/projects/").trim_end_matches("/export.pdf");
                match ctx.export_project_pdf(project_id) {
                    Ok(value) => {
                        let bytes = fs::read(PathBuf::from(text_of(&value["path"]))).unwrap_or_default();
                        let pages_in_file = lopdf::Document::load_mem(&bytes).map(|doc| doc.get_pages().len()).unwrap_or(0);
                        let skipped = string_list(&value["skipped"]);
                        let skipped_count = value["skippedCount"].as_u64().unwrap_or(0);
                        let expected_pages = step["x-export-pages"].as_str().and_then(|text| text.parse::<usize>().ok());
                        let expected_skipped = step["x-export-skipped-count"].as_str().and_then(|text| text.parse::<u64>().ok()).unwrap_or(0);
                        let names = if skipped.is_empty() {
                            None
                        } else {
                            let head: Vec<Value> = skipped.iter().take(10).map(|name| Value::String(name.clone())).collect();
                            Some(encode_uri_component(&serde_json::to_string(&Value::Array(head)).unwrap()))
                        };
                        let page_count = value["pageCount"].as_u64().unwrap_or(0);
                        let ok = bytes.starts_with(b"%PDF-")
                            && step["bytesHead"].as_str() == Some("%PDF-")
                            && expected_pages == Some(pages_in_file)
                            && u64::try_from(pages_in_file).unwrap_or(0) == page_count
                            && expected_skipped == skipped_count
                            && step["x-export-skipped-names"].as_str() == names.as_deref();
                        if ok {
                            None
                        } else {
                            Some(format!(
                                "第 {index} 步「{name}」：PDF 导出结果不一致：页数 {pages_in_file}（Node {}），跳过 {} 个（Node {}），跳过名单 {:?}（Node {:?}）",
                                step["x-export-pages"],
                                skipped_count,
                                step["x-export-skipped-count"],
                                names,
                                step["x-export-skipped-names"]
                            ))
                        }
                    }
                    Err(err) if err.status == expected_status => None,
                    Err(err) => Some(format!("第 {index} 步「{name}」：导出 PDF 失败：{}", err.message)),
                }
            }
            other => Some(format!("第 {index} 步「{name}」：未知的步骤类型 {other}")),
        };
        if let Some(problem) = problem {
            problems.push(problem);
        }
    }

    assert!(
        problems.is_empty(),
        "与 Node 版录制结果有 {} 处不一致：\n\n{}",
        problems.len(),
        problems.iter().take(15).cloned().collect::<Vec<_>>().join("\n\n")
    );
}
