//! 建表、种子数据、备份。对应 Node 版 `src/db.mjs`。
//!
//! 单文件模式：journal_mode=DELETE，避免 -wal/-shm 旁路文件。
//! 数据结构与 Node 版完全一致（`PRAGMA user_version` = 3），两种程序可以交替打开同一个文件。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{params, Connection};

use crate::config::{now_iso, timestamp_for_file, BACKUP_DIRNAME};
use crate::error::{AppError, AppResult};

pub const SCHEMA_VERSION: i64 = 3;

/// 全局设置默认值：每天餐标 100 元（餐饮补助按天计算）。
pub const DEFAULT_MEAL_RATE_CENTS: i64 = 10000;

/// 全局设置表（键值对），目前用于存放每天餐标。
const APP_SETTINGS_TABLE_SQL: &str = "
CREATE TABLE IF NOT EXISTS app_settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
";

/// 报销分类表单独成段：v1→v2 迁移时只重放这一段，避免索引引用尚不存在的列。
const REIMBURSE_TABLE_SQL: &str = "
CREATE TABLE IF NOT EXISTS reimburse_categories (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  sort_order INTEGER NOT NULL DEFAULT 0,
  builtin INTEGER NOT NULL DEFAULT 0,
  count_mode TEXT NOT NULL DEFAULT 'count' CHECK (count_mode IN ('count', 'days')),
  created_at TEXT NOT NULL
);
";

const SCHEMA_HEAD_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS projects (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  start_date TEXT NOT NULL,
  end_date TEXT,
  content TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'done', 'archived')),
  meal_days INTEGER,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS categories (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  sort_order INTEGER NOT NULL DEFAULT 0,
  builtin INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS credential_types (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  builtin INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS category_requirements (
  category_id TEXT NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
  credential_type_id TEXT NOT NULL REFERENCES credential_types(id) ON DELETE RESTRICT,
  required INTEGER NOT NULL DEFAULT 1,
  sort_order INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (category_id, credential_type_id)
);

CREATE TABLE IF NOT EXISTS items (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  category_id TEXT REFERENCES categories(id) ON DELETE SET NULL,
  expense_date TEXT NOT NULL,
  amount_cents INTEGER,
  payee TEXT NOT NULL DEFAULT '',
  note TEXT NOT NULL DEFAULT '',
  invoice_no TEXT NOT NULL DEFAULT '',
  reimburse_status TEXT NOT NULL DEFAULT 'pending' CHECK (reimburse_status IN ('pending', 'submitted', 'reimbursed')),
  deadline TEXT,
  reimburse_category_id TEXT REFERENCES reimburse_categories(id) ON DELETE SET NULL,
  nights INTEGER,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS item_requirements (
  id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  credential_type_id TEXT NOT NULL REFERENCES credential_types(id) ON DELETE RESTRICT,
  required INTEGER NOT NULL DEFAULT 1,
  satisfied_manual INTEGER NOT NULL DEFAULT 0,
  note TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  UNIQUE (item_id, credential_type_id)
);
"#;

const SCHEMA_TAIL_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS attachments (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  item_id TEXT REFERENCES items(id) ON DELETE CASCADE,
  credential_type_id TEXT REFERENCES credential_types(id) ON DELETE SET NULL,
  filename TEXT NOT NULL,
  mime TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  sha256 TEXT NOT NULL,
  data BLOB NOT NULL,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_items_project ON items(project_id);
CREATE INDEX IF NOT EXISTS idx_items_date ON items(expense_date);
CREATE INDEX IF NOT EXISTS idx_items_category ON items(category_id);
CREATE INDEX IF NOT EXISTS idx_items_status ON items(reimburse_status);
CREATE INDEX IF NOT EXISTS idx_req_item ON item_requirements(item_id);
CREATE INDEX IF NOT EXISTS idx_req_type ON item_requirements(credential_type_id);
CREATE INDEX IF NOT EXISTS idx_att_item ON attachments(item_id);
CREATE INDEX IF NOT EXISTS idx_att_project ON attachments(project_id);
CREATE INDEX IF NOT EXISTS idx_att_type ON attachments(credential_type_id);
CREATE INDEX IF NOT EXISTS idx_items_reimburse_cat ON items(reimburse_category_id);
"#;

/// 完整建表语句：基础表 → 报销分类表 → 全局设置表 → 附件表与索引。
/// 表顺序与 Node 版 SCHEMA_SQL 一致（items 的外键引用 reimburse_categories）。
fn schema_sql() -> String {
    format!("{SCHEMA_HEAD_SQL}\n{REIMBURSE_TABLE_SQL}\n{APP_SETTINGS_TABLE_SQL}\n{SCHEMA_TAIL_SQL}")
}

pub struct SeedCategory {
    pub id: &'static str,
    pub name: &'static str,
    pub sort: i64,
    /// 凭据模板；`类型:optional` 表示可选凭据。
    pub template: &'static [&'static str],
}

pub const SEED_CATEGORIES: &[SeedCategory] = &[
    SeedCategory { id: "cat_taxi", name: "打车", sort: 10, template: &["ct_itinerary", "ct_payment", "ct_invoice"] },
    SeedCategory { id: "cat_train_plane", name: "火车/飞机", sort: 20, template: &["ct_itinerary", "ct_payment", "ct_invoice"] },
    SeedCategory { id: "cat_hotel", name: "住宿", sort: 30, template: &["ct_invoice", "ct_payment", "ct_hotel:optional"] },
    SeedCategory { id: "cat_food", name: "餐饮", sort: 40, template: &["ct_invoice", "ct_payment"] },
    SeedCategory { id: "cat_meeting", name: "会议", sort: 50, template: &["ct_invoice", "ct_approval"] },
    SeedCategory { id: "cat_office", name: "办公用品", sort: 60, template: &["ct_invoice", "ct_payment"] },
    SeedCategory { id: "cat_post", name: "邮寄", sort: 70, template: &["ct_invoice", "ct_payment"] },
    SeedCategory { id: "cat_other", name: "其他", sort: 80, template: &["ct_invoice"] },
];

pub struct SeedCredentialType {
    pub id: &'static str,
    pub name: &'static str,
    pub sort: i64,
}

pub const SEED_CREDENTIAL_TYPES: &[SeedCredentialType] = &[
    SeedCredentialType { id: "ct_invoice", name: "发票", sort: 10 },
    SeedCredentialType { id: "ct_itinerary", name: "行程单", sort: 20 },
    SeedCredentialType { id: "ct_payment", name: "付款记录", sort: 30 },
    SeedCredentialType { id: "ct_hotel", name: "酒店水单", sort: 40 },
    SeedCredentialType { id: "ct_approval", name: "审批单", sort: 50 },
    SeedCredentialType { id: "ct_reimbursement", name: "报销单", sort: 60 },
    SeedCredentialType { id: "ct_other", name: "其他凭据", sort: 70 },
];

/// 报销汇总表的内置分类（城市间交通费是车船票/飞机票/保险退票费的统称，不单列一行）。
/// `mode = "days"` 表示按“天数”而不是“单据数量”统计。
pub struct SeedReimburseCategory {
    pub id: &'static str,
    pub name: &'static str,
    pub sort: i64,
    pub mode: &'static str,
}

pub const SEED_REIMBURSE_CATEGORIES: &[SeedReimburseCategory] = &[
    SeedReimburseCategory { id: "rc_train_boat", name: "车、船票", sort: 10, mode: "count" },
    SeedReimburseCategory { id: "rc_flight", name: "飞机票", sort: 20, mode: "count" },
    SeedReimburseCategory { id: "rc_insurance", name: "保险费/退票费", sort: 30, mode: "count" },
    SeedReimburseCategory { id: "rc_city", name: "市内交通费", sort: 40, mode: "count" },
    SeedReimburseCategory { id: "rc_luggage", name: "行李托运费", sort: 50, mode: "count" },
    SeedReimburseCategory { id: "rc_hotel", name: "住宿费", sort: 60, mode: "days" },
];

/// 打开数据库阶段的错误：与 Node 版一样把 SQLite 的原始信息带给用户（启动失败时展示）。
fn startup_error(err: rusqlite::Error) -> AppError {
    AppError::new(err.to_string(), 500, "database_open_failed")
}

/// 打开（或创建）SQLite 数据库并保证结构就绪。
pub fn open_database(db_path: &Path) -> AppResult<Connection> {
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let existed = fs::metadata(db_path).map(|meta| meta.len() > 0).unwrap_or(false);

    let mut conn = Connection::open(db_path).map_err(startup_error)?;
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE;
         PRAGMA synchronous = FULL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )
    .map_err(startup_error)?;

    if existed {
        let mut stmt = conn.prepare("PRAGMA quick_check").map_err(startup_error)?;
        let mut rows = stmt.query([]).map_err(startup_error)?;
        let first = match rows.next().map_err(startup_error)? {
            Some(row) => row.get::<_, String>(0).map_err(startup_error)?,
            None => "ok".to_string(),
        };
        if first != "ok" {
            return Err(AppError::new(
                format!("数据文件校验失败（{first}）。请从 data/backups 目录恢复备份后再试。"),
                500,
                "database_corrupted",
            ));
        }
    }

    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        let tx = conn.transaction()?;
        tx.execute_batch(&schema_sql())?;
        seed_defaults(&tx)?;
        tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
        tx.commit()?;
    } else if version > 0 && version < SCHEMA_VERSION {
        migrate_database(&mut conn, version, db_path)?;
    } else if version > SCHEMA_VERSION {
        return Err(AppError::new(
            format!("数据文件版本（v{version}）高于当前程序支持的版本（v{SCHEMA_VERSION}），请升级程序。"),
            500,
            "database_version_too_new",
        ));
    }

    Ok(conn)
}

/// 逐版本升级；升级前先备份（遵循“先备份再加字段”）。
fn migrate_database(conn: &mut Connection, from_version: i64, db_path: &Path) -> AppResult<()> {
    let has_data: i64 = conn.query_row("SELECT COUNT(*) AS n FROM projects", [], |row| row.get("n"))?;
    if has_data > 0 {
        let backup_dir = db_path
            .parent()
            .map(|parent| parent.join(BACKUP_DIRNAME))
            .unwrap_or_else(|| PathBuf::from(BACKUP_DIRNAME));
        match backup_database(conn, &backup_dir, "migrate") {
            Ok(backup) => eprintln!("[升级] 已备份数据到 {}", backup.file.display()),
            Err(err) => eprintln!("[升级] 备份失败（继续升级）：{err}"),
        }
    }

    let tx = conn.transaction()?;
    if from_version < 2 {
        migrate_to_v2(&tx)?;
    }
    if from_version < 3 {
        migrate_to_v3(&tx)?;
    }
    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    tx.commit()?;
    Ok(())
}

fn table_columns(conn: &Connection, table: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>("name"))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(columns)
}

/// v1 → v2：新增报销分类表和条目上的报销分类 / 天数字段。
fn migrate_to_v2(conn: &Connection) -> AppResult<()> {
    // 只重放报销分类表（不能重放完整 SCHEMA_SQL：其中的索引引用了旧库还没有的列）。
    conn.execute_batch(REIMBURSE_TABLE_SQL)?;
    let columns = table_columns(conn, "items")?;
    if !columns.iter().any(|column| column == "reimburse_category_id") {
        conn.execute_batch(
            "ALTER TABLE items ADD COLUMN reimburse_category_id TEXT REFERENCES reimburse_categories(id) ON DELETE SET NULL",
        )?;
    }
    if !columns.iter().any(|column| column == "nights") {
        conn.execute_batch("ALTER TABLE items ADD COLUMN nights INTEGER")?;
    }
    conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_items_reimburse_cat ON items(reimburse_category_id)")?;
    seed_reimburse_defaults(conn)
}

/// v2 → v3：新增全局设置表（每天餐标）和项目上的餐标报销天数字段。
fn migrate_to_v3(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(APP_SETTINGS_TABLE_SQL)?;
    let columns = table_columns(conn, "projects")?;
    if !columns.iter().any(|column| column == "meal_days") {
        conn.execute_batch("ALTER TABLE projects ADD COLUMN meal_days INTEGER")?;
    }
    seed_app_settings(conn)
}

fn seed_defaults(conn: &Connection) -> AppResult<()> {
    let now = now_iso();
    for kind in SEED_CREDENTIAL_TYPES {
        conn.execute(
            "INSERT INTO credential_types (id, name, builtin, sort_order, created_at) VALUES (?1, ?2, 1, ?3, ?4)",
            params![kind.id, kind.name, kind.sort, now],
        )?;
    }

    for category in SEED_CATEGORIES {
        conn.execute(
            "INSERT INTO categories (id, name, sort_order, builtin) VALUES (?1, ?2, ?3, 1)",
            params![category.id, category.name, category.sort],
        )?;
    }

    for category in SEED_CATEGORIES {
        for (index, entry) in category.template.iter().enumerate() {
            let (type_id, flag) = entry.split_once(':').unwrap_or((entry, ""));
            let required = if flag == "optional" { 0 } else { 1 };
            conn.execute(
                "INSERT INTO category_requirements (category_id, credential_type_id, required, sort_order) VALUES (?1, ?2, ?3, ?4)",
                params![category.id, type_id, required, index as i64],
            )?;
        }
    }

    seed_reimburse_defaults(conn)?;
    seed_app_settings(conn)
}

/// 写入默认全局设置；使用 INSERT OR IGNORE，避免覆盖用户已改过的餐标。
fn seed_app_settings(conn: &Connection) -> AppResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO app_settings (key, value) VALUES (?1, ?2)",
        params!["meal_rate_cents", DEFAULT_MEAL_RATE_CENTS.to_string()],
    )?;
    Ok(())
}

fn seed_reimburse_defaults(conn: &Connection) -> AppResult<()> {
    let now = now_iso();
    for category in SEED_REIMBURSE_CATEGORIES {
        conn.execute(
            "INSERT OR IGNORE INTO reimburse_categories (id, name, sort_order, builtin, count_mode, created_at) VALUES (?1, ?2, ?3, 1, ?4, ?5)",
            params![category.id, category.name, category.sort, category.mode, now],
        )?;
    }
    Ok(())
}

pub struct BackupEntry {
    /// 备份目录下的文件名。
    pub name: Option<String>,
    pub file: PathBuf,
    pub size_bytes: u64,
    pub mtime: SystemTime,
}

/// 生成唯一备份文件（VACUUM INTO，得到完整独立的单文件副本）。
pub fn backup_database(conn: &Connection, backup_dir: &Path, label: &str) -> AppResult<BackupEntry> {
    fs::create_dir_all(backup_dir)?;
    let base = format!("{label}-{}", timestamp_for_file(None));
    let mut file = backup_dir.join(format!("{base}.db"));
    let mut suffix = 1;
    while file.exists() {
        file = backup_dir.join(format!("{base}-{suffix}.db"));
        suffix += 1;
    }
    let target = file.to_string_lossy().into_owned();
    conn.execute("VACUUM INTO ?1", [&target])?;
    let meta = fs::metadata(&file)?;
    prune_backups(backup_dir, 10);
    Ok(BackupEntry {
        name: file.file_name().map(|name| name.to_string_lossy().into_owned()),
        file,
        size_bytes: meta.len(),
        mtime: meta.modified()?,
    })
}

pub fn list_backups(backup_dir: &Path) -> Vec<BackupEntry> {
    let Ok(entries) = fs::read_dir(backup_dir) else {
        return Vec::new();
    };
    let mut backups: Vec<BackupEntry> = entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_string_lossy().ends_with(".db")
                && entry.path().is_file()
        })
        .filter_map(|entry| {
            let meta = fs::metadata(entry.path()).ok()?;
            Some(BackupEntry {
                name: entry.file_name().into_string().ok(),
                file: entry.path(),
                size_bytes: meta.len(),
                mtime: meta.modified().ok()?,
            })
        })
        .collect();
    // 最新的排在最前面。
    backups.sort_by_key(|entry| std::cmp::Reverse(entry.mtime));
    backups
}

fn prune_backups(backup_dir: &Path, keep: usize) {
    for stale in list_backups(backup_dir).into_iter().skip(keep) {
        // Windows 上文件被杀毒软件/索引程序短暂占用时删除会失败，重试几次；
        // 仍然失败就留到下次备份再清（宁可多留一份，也不误删）。
        for attempt in 0..3 {
            if fs::remove_file(&stale.file).is_ok() {
                break;
            }
            if attempt < 2 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let digest = Sha256::digest(data);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let unique = format!("{}-{}", std::process::id(), nanos());
            let dir = std::env::temp_dir().join(format!("invoice-db-{tag}-{unique}"));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn nanos() -> u128 {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    }

    fn scalar(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn insert_project(conn: &Connection, id: &str) {
        let now = now_iso();
        conn.execute(
            "INSERT INTO projects (id, name, start_date, content, created_at, updated_at) VALUES (?1, '测试项目', '2026-11-10', '内容', ?2, ?2)",
            params![id, now],
        )
        .unwrap();
    }

    #[test]
    fn fresh_database_is_created_and_seeded() {
        let dir = TempDir::new("fresh");
        let db_path = dir.0.join("invoice-manager.db");
        let conn = open_database(&db_path).unwrap();

        assert_eq!(scalar(&conn, "PRAGMA user_version"), 3);
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM credential_types"), 7);
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM categories"), 8);
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM category_requirements"), 18);
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM reimburse_categories"), 6);
        let rate: String = conn
            .query_row("SELECT value FROM app_settings WHERE key = 'meal_rate_cents'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rate, "10000");
        // 住宿的“酒店水单”默认可选。
        let optional: i64 = conn
            .query_row(
                "SELECT required FROM category_requirements WHERE category_id = 'cat_hotel' AND credential_type_id = 'ct_hotel'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(optional, 0);
        let journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0)).unwrap();
        assert_eq!(journal_mode.to_lowercase(), "delete");
        assert_eq!(scalar(&conn, "PRAGMA foreign_keys"), 1);
        assert!(!dir.0.join("invoice-manager.db-journal").exists());

        // 再次打开不会重复播种。
        insert_project(&conn, "p1");
        drop(conn);
        let conn = open_database(&db_path).unwrap();
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM projects"), 1);
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM categories"), 8);
        // 停止运行后数据目录里只有一个 .db 文件。
        drop(conn);
        let files: Vec<String> = fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(files, vec!["invoice-manager.db".to_string()]);
    }

    #[test]
    fn backup_is_standalone_and_only_ten_are_kept() {
        let dir = TempDir::new("backup");
        let db_path = dir.0.join("invoice-manager.db");
        let conn = open_database(&db_path).unwrap();
        insert_project(&conn, "p1");
        let backup_dir = dir.0.join("backups");

        let first = backup_database(&conn, &backup_dir, "manual").unwrap();
        assert!(first.name.as_deref().unwrap().starts_with("manual-"));
        assert!(first.name.as_deref().unwrap().ends_with(".db"));
        assert!(first.size_bytes > 0);
        assert!(first.file.exists());

        // 备份可独立打开，且是完整副本。
        let copy = Connection::open(&first.file).unwrap();
        assert_eq!(scalar(&copy, "SELECT COUNT(*) FROM projects"), 1);
        // Windows 上文件被打开时不能删除；先关掉再生成备份，否则清理旧备份会失败，
        // 目录里会多留一个文件（只影响测试，应用里不会长期打开备份文件）。
        drop(copy);

        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(2));
            backup_database(&conn, &backup_dir, "auto").unwrap();
        }
        let backups = list_backups(&backup_dir);
        assert_eq!(backups.len(), 10);
        assert!(backups.windows(2).all(|pair| pair[0].mtime >= pair[1].mtime));
        assert!(backups.iter().all(|entry| entry.name.as_deref().unwrap().starts_with("auto-")));
    }

    #[test]
    fn missing_backup_dir_means_no_backups() {
        let dir = TempDir::new("nobackup");
        assert!(list_backups(&dir.0.join("backups")).is_empty());
    }

    #[test]
    fn upgrade_v2_adds_meal_settings() {
        let dir = TempDir::new("v2");
        let db_path = dir.0.join("invoice-manager.db");
        {
            let conn = open_database(&db_path).unwrap();
            insert_project(&conn, "p1");
            // 构造 v2 数据文件：去掉 v3 才引入的全局设置表和项目餐补天数列。
            conn.execute_batch("DROP TABLE app_settings; ALTER TABLE projects DROP COLUMN meal_days; PRAGMA user_version = 2;").unwrap();
        }

        let conn = open_database(&db_path).unwrap();
        assert_eq!(scalar(&conn, "PRAGMA user_version"), 3);
        let columns = table_columns(&conn, "projects").unwrap();
        assert!(columns.iter().any(|column| column == "meal_days"));
        let rate: String = conn
            .query_row("SELECT value FROM app_settings WHERE key = 'meal_rate_cents'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rate, "10000");
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM projects"), 1);
        // 升级前先备份。
        assert_eq!(list_backups(&dir.0.join("backups")).len(), 1);
    }

    #[test]
    fn upgrade_v1_adds_reimburse_tables_and_columns() {
        let dir = TempDir::new("v1");
        let db_path = dir.0.join("invoice-manager.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(V1_SCHEMA_SQL).unwrap();
            insert_project(&conn, "p1");
            let now = now_iso();
            conn.execute(
                "INSERT INTO items (id, project_id, title, expense_date, amount_cents, created_at, updated_at) VALUES ('i1', 'p1', '打车', '2026-11-10', 2500, ?1, ?1)",
                [&now],
            )
            .unwrap();
            conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        }

        let conn = open_database(&db_path).unwrap();
        assert_eq!(scalar(&conn, "PRAGMA user_version"), 3);
        let item_columns = table_columns(&conn, "items").unwrap();
        assert!(item_columns.iter().any(|column| column == "reimburse_category_id"));
        assert!(item_columns.iter().any(|column| column == "nights"));
        assert!(table_columns(&conn, "projects").unwrap().iter().any(|column| column == "meal_days"));
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM reimburse_categories"), 6);
        assert_eq!(scalar(&conn, "SELECT COUNT(*) FROM items"), 1);
        let nights: Option<i64> = conn.query_row("SELECT nights FROM items WHERE id = 'i1'", [], |row| row.get(0)).unwrap();
        assert_eq!(nights, None);
        assert_eq!(list_backups(&dir.0.join("backups")).len(), 1);
    }

    #[test]
    fn empty_database_upgrades_without_backup() {
        let dir = TempDir::new("v2-empty");
        let db_path = dir.0.join("invoice-manager.db");
        {
            let conn = open_database(&db_path).unwrap();
            conn.execute_batch("DROP TABLE app_settings; ALTER TABLE projects DROP COLUMN meal_days; PRAGMA user_version = 2;").unwrap();
        }
        open_database(&db_path).unwrap();
        assert!(!dir.0.join("backups").exists());
    }

    #[test]
    fn refuses_newer_version_and_corrupt_file() {
        let dir = TempDir::new("guards");
        let newer = dir.0.join("newer.db");
        {
            let conn = open_database(&newer).unwrap();
            conn.execute_batch("PRAGMA user_version = 99;").unwrap();
        }
        let err = open_database(&newer).err().unwrap();
        assert_eq!(err.message, "数据文件版本（v99）高于当前程序支持的版本（v3），请升级程序。");

        let garbage = dir.0.join("garbage.db");
        fs::write(&garbage, b"this is definitely not a sqlite database file").unwrap();
        let err = open_database(&garbage).err().unwrap();
        assert_eq!(err.code, "database_open_failed");

        let corrupt = dir.0.join("corrupt.db");
        {
            let conn = open_database(&corrupt).unwrap();
            // 写入足够多的数据，保证有多个数据页。
            for index in 0..300 {
                insert_project(&conn, &format!("p{index}"));
            }
        }
        // 把最后一个数据页整体清零（结构损坏但文件头完好），quick_check 应能发现。
        let mut bytes = fs::read(&corrupt).unwrap();
        let page_size = u16::from_be_bytes([bytes[16], bytes[17]]) as usize;
        let last_page = bytes.len() - page_size;
        bytes[last_page..].fill(0);
        fs::write(&corrupt, bytes).unwrap();
        let err = open_database(&corrupt).unwrap_err();
        assert!(
            err.message.starts_with("数据文件校验失败") || err.code == "database_open_failed",
            "{}",
            err.message
        );
    }

    /// v1 版的结构：没有报销分类、天数、餐标相关内容。
    const V1_SCHEMA_SQL: &str = r#"
CREATE TABLE projects (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  start_date TEXT NOT NULL,
  end_date TEXT,
  content TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'done', 'archived')),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE categories (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  sort_order INTEGER NOT NULL DEFAULT 0,
  builtin INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE credential_types (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  builtin INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
CREATE TABLE category_requirements (
  category_id TEXT NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
  credential_type_id TEXT NOT NULL REFERENCES credential_types(id) ON DELETE RESTRICT,
  required INTEGER NOT NULL DEFAULT 1,
  sort_order INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (category_id, credential_type_id)
);
CREATE TABLE items (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  category_id TEXT REFERENCES categories(id) ON DELETE SET NULL,
  expense_date TEXT NOT NULL,
  amount_cents INTEGER,
  payee TEXT NOT NULL DEFAULT '',
  note TEXT NOT NULL DEFAULT '',
  invoice_no TEXT NOT NULL DEFAULT '',
  reimburse_status TEXT NOT NULL DEFAULT 'pending' CHECK (reimburse_status IN ('pending', 'submitted', 'reimbursed')),
  deadline TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE item_requirements (
  id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  credential_type_id TEXT NOT NULL REFERENCES credential_types(id) ON DELETE RESTRICT,
  required INTEGER NOT NULL DEFAULT 1,
  satisfied_manual INTEGER NOT NULL DEFAULT 0,
  note TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  UNIQUE (item_id, credential_type_id)
);
CREATE TABLE attachments (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  item_id TEXT REFERENCES items(id) ON DELETE CASCADE,
  credential_type_id TEXT REFERENCES credential_types(id) ON DELETE SET NULL,
  filename TEXT NOT NULL,
  mime TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  sha256 TEXT NOT NULL,
  data BLOB NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX idx_items_project ON items(project_id);
CREATE INDEX idx_items_date ON items(expense_date);
CREATE INDEX idx_items_category ON items(category_id);
CREATE INDEX idx_items_status ON items(reimburse_status);
CREATE INDEX idx_req_item ON item_requirements(item_id);
CREATE INDEX idx_req_type ON item_requirements(credential_type_id);
CREATE INDEX idx_att_item ON attachments(item_id);
CREATE INDEX idx_att_project ON attachments(project_id);
CREATE INDEX idx_att_type ON attachments(credential_type_id);
"#;
}
