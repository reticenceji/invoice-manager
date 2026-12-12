//! 生成演示数据（仅用于验收/截图，写入独立的 *demo* 目录）。
//!
//! 对应 Node 版 `scripts/seed-demo.mjs`。
//!
//! 用法：`seed-demo [目录名]`
//! - 默认目录名为 `data-demo`；
//! - 相对路径相对**当前工作目录**解析（原 Node 脚本相对仓库根目录解析）；
//! - 为防止误删真实数据，目录名（basename）必须包含 `demo`（不区分大小写），否则报错退出。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use invoice_manager::config::{lexical_normalize, BACKUP_DIRNAME, DB_FILENAME};
use invoice_manager::db::open_database;
use invoice_manager::error::AppResult;
use invoice_manager::repo::attachment::AttachmentInput;
use invoice_manager::repo::Repo;

/// 默认单附件大小上限（50MB，与 Node 版默认值一致）。
const DEFAULT_MAX_UPLOAD_BYTES: i64 = 50 * 1024 * 1024;

/// 1x1 透明 PNG（原脚本中 base64 解码后的字节）。
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc, 0xcf, 0xc0, 0x50,
    0x0f, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xa9, 0x8c, 0x21, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// 最小可用演示 PDF（与原脚本内容逐字节一致）。
const PDF: &[u8] = b"%PDF-1.4\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n\
4 0 obj << /Length 44 >> stream\n\
BT /F1 20 Tf 72 760 Td (Invoice demo PDF) Tj ET\n\
endstream\n\
endobj\n\
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n\
trailer << /Root 1 0 R >>\n\
%%EOF\n";

pub fn main() {
    if let Err(err) = run() {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let dir_arg = std::env::args()
        .nth(1)
        .filter(|arg| !arg.is_empty())
        .unwrap_or_else(|| "data-demo".to_string());

    let cwd = std::env::current_dir().map_err(|err| format!("无法获取当前工作目录：{err}"))?;
    let dir = resolve_from_cwd(&dir_arg, &cwd);

    // 安全检查：必须在任何删除或创建目录之前执行。
    let basename = dir
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    if !basename.to_ascii_lowercase().contains("demo") {
        return Err("为安全起见，演示数据目录名必须包含 demo。".to_string());
    }

    if let Err(err) = fs::remove_dir_all(&dir) {
        if err.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("清理已有演示目录失败（{}）：{err}", dir.display()));
        }
    }
    fs::create_dir_all(&dir).map_err(|err| format!("创建演示目录失败（{}）：{err}", dir.display()))?;

    let db_path = dir.join(DB_FILENAME);
    let backup_dir = dir.join(BACKUP_DIRNAME);

    seed_all(&db_path, &backup_dir).map_err(|err| format!("生成演示数据失败：{err}"))?;

    println!("演示数据已生成：{}", db_path.display());
    Ok(())
}

/// 相对当前工作目录解析路径，并进行词法规范化。
fn resolve_from_cwd(raw: &str, cwd: &Path) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        lexical_normalize(path)
    } else {
        lexical_normalize(&cwd.join(path))
    }
}

/// 按凭据名称为条目批量挂接演示附件（PNG 或 PDF）。
fn attach(repo: &Repo, item: &Value, names: &[&str], png: bool) -> AppResult<()> {
    let item_id = item["id"].as_str().unwrap_or_default();
    let title = item["title"].as_str().unwrap_or_default();
    let clean_title: String = title
        .chars()
        .filter(|ch| !matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    let requirements = item["requirements"].as_array();

    for &name in names {
        let Some(req) = requirements.and_then(|list| {
            list.iter()
                .find(|req| req["credentialName"].as_str() == Some(name))
        }) else {
            continue;
        };
        let Some(ct_id) = req["credentialTypeId"].as_str() else {
            continue;
        };
        let ext = if png { "png" } else { "pdf" };
        let filename = format!("{name}-{clean_title}.{ext}");
        repo.add_attachment(&AttachmentInput {
            project_id: None,
            item_id: Some(item_id.to_string()),
            credential_type_id: Some(ct_id.to_string()),
            filename,
            mime: if png { "image/png" } else { "application/pdf" }.to_string(),
            data: if png { PNG } else { PDF }.to_vec(),
        })?;
    }
    Ok(())
}

fn seed_all(db_path: &Path, backup_dir: &Path) -> AppResult<()> {
    let conn = open_database(db_path)?;
    let repo = Repo::new(
        conn,
        db_path.to_path_buf(),
        backup_dir.to_path_buf(),
        DEFAULT_MAX_UPLOAD_BYTES,
    );

    /* ------------------------------------------------------------------ */
    /* 项目一：杭州浙大出差                                                */
    /* ------------------------------------------------------------------ */
    let p1 = repo.create_project(&json!({
        "name": "杭州浙大出差",
        "start_date": "2026-11-10",
        "end_date": "2026-11-12",
        "content": "参加浙江大学紫金港校区合作会议，汇报项目进展并讨论下一阶段数据采集安排。",
        "status": "active",
    }))?;
    let p1_id = p1["id"].as_str().unwrap_or_default();

    let taxi1 = repo.create_item(
        p1_id,
        &json!({
            "title": "打车去紫金港",
            "category_id": "cat_taxi",
            "expense_date": "2026-11-10",
            "amount": "88.50",
            "payee": "滴滴出行",
            "note": "酒店到浙大紫金港校区",
            "reimburse_status": "pending",
            "deadline": "2026-11-30",
        }),
    )?;
    attach(&repo, &taxi1, &["行程单", "付款记录", "发票"], true)?;
    attach(&repo, &taxi1, &["发票"], false)?;

    let taxi2 = repo.create_item(
        p1_id,
        &json!({
            "title": "杭州东站打车到酒店",
            "category_id": "cat_taxi",
            "expense_date": "2026-11-10",
            "amount": "46.00",
            "payee": "高德打车",
            "note": "还缺付款记录与发票",
            "reimburse_status": "pending",
        }),
    )?;
    attach(&repo, &taxi2, &["行程单"], true)?;

    let hotel1 = repo.create_item(
        p1_id,
        &json!({
            "title": "住宿两晚（紫金港附近酒店）",
            "category_id": "cat_hotel",
            "expense_date": "2026-11-10",
            "amount": "680.00",
            "payee": "杭州紫金港某酒店",
            "note": "两晚含早",
            "reimburse_status": "submitted",
            "deadline": "2026-12-05",
        }),
    )?;
    attach(&repo, &hotel1, &["发票", "付款记录"], false)?;

    let dinner = repo.create_item(
        p1_id,
        &json!({
            "title": "会议工作餐",
            "category_id": "cat_food",
            "expense_date": "2026-11-11",
            "amount": "128.00",
            "payee": "浙大食堂",
            "reimburse_status": "pending",
        }),
    )?;
    attach(&repo, &dinner, &["发票", "付款记录"], true)?;

    /* ------------------------------------------------------------------ */
    /* 项目二：上海客户拜访                                                */
    /* ------------------------------------------------------------------ */
    let p2 = repo.create_project(&json!({
        "name": "上海客户拜访",
        "start_date": "2026-10-20",
        "end_date": "2026-10-21",
        "content": "拜访上海客户，确认合同细节与交付计划。",
        "status": "done",
    }))?;
    let p2_id = p2["id"].as_str().unwrap_or_default();

    repo.create_item(
        p2_id,
        &json!({
            "title": "高铁票（杭州东 → 上海虹桥）",
            "category_id": "cat_train_plane",
            "expense_date": "2026-10-20",
            "amount": "73.00",
            "payee": "铁路 12306",
            "note": "凭据尚未整理",
            "reimburse_status": "pending",
        }),
    )?;

    let hotel2 = repo.create_item(
        p2_id,
        &json!({
            "title": "上海住宿一晚",
            "category_id": "cat_hotel",
            "expense_date": "2026-10-20",
            "amount": "520.00",
            "payee": "上海某酒店",
            "reimburse_status": "pending",
        }),
    )?;
    attach(&repo, &hotel2, &["发票"], false)?;

    let dinner2 = repo.create_item(
        p2_id,
        &json!({
            "title": "客户晚餐",
            "category_id": "cat_food",
            "expense_date": "2026-10-20",
            "amount": "356.00",
            "payee": "某餐厅",
            "reimburse_status": "reimbursed",
        }),
    )?;
    attach(&repo, &dinner2, &["发票", "付款记录"], true)?;

    /* ------------------------------------------------------------------ */
    /* 项目三：办公用品采购（演示逾期提醒）                                */
    /* ------------------------------------------------------------------ */
    let p3 = repo.create_project(&json!({
        "name": "办公用品采购",
        "start_date": "2026-11-05",
        "content": "采购显示器支架与键盘，改善工位。",
        "status": "done",
    }))?;
    let p3_id = p3["id"].as_str().unwrap_or_default();

    let office = repo.create_item(
        p3_id,
        &json!({
            "title": "显示器支架",
            "category_id": "cat_office",
            "expense_date": "2026-11-05",
            "amount": "199.00",
            "payee": "京东",
            "note": "还差付款记录，且已过报销截止日期",
            "reimburse_status": "pending",
            "deadline": "2026-11-20",
        }),
    )?;
    attach(&repo, &office, &["发票"], false)?;

    // 显式释放 Repo 以关闭 SQLite 连接。
    drop(repo);
    Ok(())
}
