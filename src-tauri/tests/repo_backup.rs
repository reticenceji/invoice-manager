//! 备份与单文件存储。
//!
//! 移植自 Node 版 `tests/db.test.mjs`：
//! -「备份：VACUUM INTO 生成可独立打开的单文件副本」
//! -「数据文件：事务后不产生 -wal / -shm 旁路文件」
//! 并补充自动备份的 24 小时间隔逻辑（Node 版 `server.mjs` 启动时调用 `maybeAutoBackup`）。

mod common;

use std::fs;
use std::time::{Duration, SystemTime};

use invoice_manager::db::open_database;
use invoice_manager::repo::attachment::AttachmentInput;
use serde_json::json;

/// 与 Node 版 `tests/helpers.mjs` 的 PNG_BYTES 相同的占位内容（只用于占位，不是真实图片）。
const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\xE5\x8F\x91\xE7\xA5\xA8\xE5\x9B\xBE\xE7\x89\x87\xE5\x8D\xA0\xE4\xBD\x8D\xE5\x86\x85\xE5\xAE\xB9";

#[test]
fn backup_is_a_standalone_single_file_copy() {
    let t = common::TempDb::default("backup");
    let repo = t.repo();
    let project = common::seed_project(repo);

    let backup = repo.backup("manual").unwrap();
    assert!(backup.file.exists());
    assert!(backup.name.as_deref().unwrap().starts_with("manual-"));
    let header = fs::read(&backup.file).unwrap()[..15].to_vec();
    assert_eq!(header, b"SQLite format 3");

    // 备份是完整独立的副本，可以直接用程序打开。
    let restored = open_database(&backup.file).unwrap();
    let count: i64 = restored
        .query_row("SELECT COUNT(*) AS n FROM projects", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    let name: String = restored
        .query_row("SELECT name FROM projects", [], |row| row.get(0))
        .unwrap();
    assert_eq!(name, project["name"].as_str().unwrap());
    drop(restored);

    let backups = repo.list_backups();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].name, backup.name);
    assert!(backup.size_bytes > 0);
}

#[test]
fn no_wal_shm_or_journal_sidecar_files_after_writes() {
    let t = common::TempDb::default("single-file");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    let item = repo
        .create_item(
            project_id,
            &json!({ "title": "打车", "category_id": "cat_taxi", "expense_date": "2026-11-10", "amount": "10" }),
        )
        .unwrap();

    repo.add_attachment(&AttachmentInput {
        project_id: None,
        item_id: Some(item["id"].as_str().unwrap().to_string()),
        credential_type_id: None,
        filename: "a.png".to_string(),
        mime: "image/png".to_string(),
        data: PNG_BYTES.to_vec(),
    })
    .unwrap();

    let mut files: Vec<String> = fs::read_dir(&t.dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, vec!["invoice-manager.db".to_string()]);
    assert!(t.db_path.is_absolute());
}

#[test]
fn auto_backup_runs_only_when_last_backup_is_older_than_24_hours() {
    let t = common::TempDb::default("auto-backup");
    let repo = t.repo();
    common::seed_project(repo);

    // 还没有备份：立即自动备份，标签为 auto。
    let first = repo.maybe_auto_backup().unwrap().expect("首次应自动备份");
    assert!(first.name.as_deref().unwrap().starts_with("auto-"));

    // 刚备份过：不再重复备份。
    assert!(repo.maybe_auto_backup().unwrap().is_none());
    assert_eq!(repo.list_backups().len(), 1);

    // 把最近一次备份的时间拨回 25 小时前：再次自动备份，保留两份。
    let file = fs::OpenOptions::new().write(true).open(&first.file).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(25 * 3600)).unwrap();
    drop(file);

    let second = repo.maybe_auto_backup().unwrap().expect("超过 24 小时应再次自动备份");
    assert_ne!(second.file, first.file);
    let backups = repo.list_backups();
    assert_eq!(backups.len(), 2);
    assert_eq!(backups[0].file, second.file, "最新的排在最前");
}
