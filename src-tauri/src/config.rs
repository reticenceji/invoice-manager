//! 配置与环境变量、config.json 读写。对应 Node 版 `src/config.mjs`。
//!
//! 配置文件位置（优先级从高到低）：
//! 1. 环境变量 `INVOICE_CONFIG` 指定的文件；
//! 2. 环境变量 `INVOICE_HOME/config.json`；
//! 3. 默认基准目录下的 `config.json`——由调用方决定（`ConfigEnv::default_home_dir`）：
//!    开发构建是仓库根目录；安装后的版本在 exe 所在目录可写时用它（便携模式），
//!    否则用系统配置目录。
//!
//! 配置优先级：环境变量 > config.json > 默认值。相对路径相对基准目录解析。

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Datelike, Local, NaiveDate, SecondsFormat, Timelike, TimeDelta, Utc};
use serde_json::{Map, Value};

use crate::jscompat::{js_number, js_to_string, js_truthy};

pub const VERSION: &str = "2.0.2";

const DEFAULT_DATA_DIR: &str = "data";
const DEFAULT_MAX_UPLOAD_MB: f64 = 50.0;
pub const DB_FILENAME: &str = "invoice-manager.db";
pub const BACKUP_DIRNAME: &str = "backups";

/// 环境变量（抽成结构体，便于测试时不改动进程环境）。
#[derive(Debug, Clone, Default)]
pub struct ConfigEnv {
    /// `INVOICE_CONFIG`：直接指定配置文件路径。
    pub invoice_config: Option<String>,
    /// `INVOICE_HOME`：配置文件与相对 dataDir 的基准目录。
    pub invoice_home: Option<String>,
    /// `INVOICE_DATA_DIR`：覆盖数据目录。
    pub invoice_data_dir: Option<String>,
    /// `INVOICE_AUTO_BACKUP=0`：关闭启动时自动备份。
    pub invoice_auto_backup: Option<String>,
    /// `INVOICE_MAX_UPLOAD_MB`：单个附件大小上限。
    pub invoice_max_upload_mb: Option<String>,
    /// 没有环境变量时使用的基准目录。
    pub default_home_dir: PathBuf,
    /// 没有配置 dataDir 时使用的默认数据目录（安装版为系统数据目录）；
    /// None 表示沿用基准目录下的 `data`（便携模式与开发构建）。
    pub default_data_dir: Option<PathBuf>,
}

impl ConfigEnv {
    pub fn from_process(default_home_dir: PathBuf) -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        Self {
            invoice_config: var("INVOICE_CONFIG"),
            invoice_home: var("INVOICE_HOME"),
            invoice_data_dir: var("INVOICE_DATA_DIR"),
            invoice_auto_backup: var("INVOICE_AUTO_BACKUP"),
            invoice_max_upload_mb: var("INVOICE_MAX_UPLOAD_MB"),
            default_home_dir,
            default_data_dir: None,
        }
    }
}

/// 已加载的运行配置。
#[derive(Debug, Clone)]
pub struct Config {
    /// 配置文件与相对 dataDir 的基准目录。
    pub home_dir: PathBuf,
    pub config_file: PathBuf,
    /// 实际生效的数据目录（绝对路径）。
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub backup_dir: PathBuf,
    pub auto_backup: bool,
    pub max_upload_mb: f64,
    /// 环境变量 `INVOICE_DATA_DIR` 的原始值（未设置时为 None）。
    pub env_data_dir: Option<String>,
    /// 数据目录是否被显式配置过（config.json 或环境变量）。
    pub data_dir_configured: bool,
    /// 配置文件里 dataDir 的原始写法（不是字符串时为 None）。
    pub configured_data_dir: Option<String>,
}

impl Config {
    /// `Math.round(maxUploadMB * 1024 * 1024)`。
    pub fn max_upload_bytes(&self) -> i64 {
        (self.max_upload_mb * 1024.0 * 1024.0).round() as i64
    }
}

/// 等价于 Node 的 `path.resolve` / `path.normalize`：纯词法规范化，不访问文件系统。
pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) | Some(Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// 等价于 Node 的 `path.isAbsolute`：除了带盘符的路径，Windows 上以 `\` 或 `/` 开头
/// （有根但没盘符，如 `/data`）的路径也算绝对路径，按当前盘符解析；Rust 的
/// `Path::is_absolute` 要求必须有盘符，会把这类路径当成相对路径拼到 home 下面。
fn is_absolute_like(path: &Path) -> bool {
    path.is_absolute() || path.has_root()
}

/// `path.resolve(p)`：相对路径相对当前工作目录解析。
pub fn resolve_path(path: &Path) -> PathBuf {
    if is_absolute_like(path) {
        lexical_normalize(path)
    } else {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        lexical_normalize(&cwd.join(path))
    }
}

/// 相对路径相对 `home_dir` 解析，绝对路径保持不变（等价于 api.mjs 的 resolveFromHome）。
pub fn resolve_from_home(raw: &str, home_dir: &Path) -> PathBuf {
    let path = Path::new(raw);
    if is_absolute_like(path) {
        lexical_normalize(path)
    } else {
        lexical_normalize(&home_dir.join(path))
    }
}

pub fn home_dir(env: &ConfigEnv) -> PathBuf {
    match &env.invoice_home {
        Some(home) => resolve_path(Path::new(home)),
        None => lexical_normalize(&env.default_home_dir),
    }
}

pub fn config_path(env: &ConfigEnv) -> PathBuf {
    match &env.invoice_config {
        Some(file) => resolve_path(Path::new(file)),
        None => home_dir(env).join("config.json"),
    }
}

pub fn load_config(env: &ConfigEnv) -> Config {
    let file_config = read_config_file(&config_path(env));
    let home_dir = home_dir(env);
    let config_file = config_path(env);

    // `{ ...DEFAULTS, ...fileConfig }`：文件里出现过的键（哪怕是 null）都会覆盖默认值。
    let mut data_dir_raw = match file_config.get("dataDir") {
        Some(value) => js_to_string(value),
        None => match &env.default_data_dir {
            Some(dir) => dir.to_string_lossy().into_owned(),
            None => DEFAULT_DATA_DIR.to_string(),
        },
    };
    let env_data_dir = env.invoice_data_dir.clone().filter(|value| !value.is_empty());
    if let Some(dir) = &env_data_dir {
        data_dir_raw = dir.clone();
    }

    let mut max_upload_mb = match file_config.get("maxUploadMB") {
        Some(value) => value.as_f64(),
        None => Some(DEFAULT_MAX_UPLOAD_MB),
    };
    if let Some(raw) = env.invoice_max_upload_mb.as_deref().filter(|value| !value.is_empty()) {
        max_upload_mb = Some(js_number(Some(raw)));
    }
    let max_upload_mb = max_upload_mb
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(DEFAULT_MAX_UPLOAD_MB);

    let mut auto_backup = match file_config.get("autoBackup") {
        Some(value) => js_truthy(value),
        None => true,
    };
    if env.invoice_auto_backup.as_deref() == Some("0") {
        auto_backup = false;
    }

    let data_dir = resolve_from_home(&data_dir_raw, &home_dir);
    Config {
        data_dir_configured: js_truthy(file_config.get("dataDir").unwrap_or(&Value::Null)) || env_data_dir.is_some(),
        env_data_dir,
        configured_data_dir: file_config
            .get("dataDir")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        db_path: data_dir.join(DB_FILENAME),
        backup_dir: data_dir.join(BACKUP_DIRNAME),
        data_dir,
        home_dir,
        config_file,
        auto_backup,
        max_upload_mb,
    }
}

/// 宽松读取：配置损坏时返回空对象，保证程序仍能启动。
pub fn read_config_file(file: &Path) -> Value {
    match read_config_file_strict(file) {
        Ok(value) => value,
        Err(message) => {
            eprintln!("[配置] {} 解析失败，已忽略：{message}", file.display());
            Value::Object(Map::new())
        }
    }
}

/// 严格读取：用于“保存数据目录”等不能静默覆盖配置的场景。
pub fn read_config_file_strict(file: &Path) -> Result<Value, String> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Object(Map::new())),
        Err(err) => return Err(err.to_string()),
    };
    let parsed: Value = serde_json::from_str(&text).map_err(|err| format!("配置文件不是合法 JSON：{err}"))?;
    if !parsed.is_object() {
        return Err("配置文件必须是 JSON 对象".to_string());
    }
    Ok(parsed)
}

/// 原子写入：合并已有字段，保留未知配置，避免写一半损坏。
pub fn write_config_file(patch: &Value, file: &Path) -> Result<Value, String> {
    let current = read_config_file_strict(file)?;
    let mut next = match current {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    if let Value::Object(entries) = patch {
        for (key, value) in entries {
            next.insert(key.clone(), value.clone());
        }
    }

    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temp = file
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join(format!(".{name}.{}.{}.tmp", std::process::id(), Utc::now().timestamp_millis()));
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(next.clone())).map_err(|err| err.to_string())?
    );
    fs::write(&temp, text).map_err(|err| err.to_string())?;
    fs::rename(&temp, file).map_err(|err| err.to_string())?;
    Ok(Value::Object(next))
}

/* ── 日期时间 ─────────────────────────────────────────────────────────── */

/// 本地日期 YYYY-MM-DD（避免 toISOString 在月初/月末跨时区偏移）。
pub fn local_date_string(date: Option<NaiveDate>) -> String {
    let date = date.unwrap_or_else(|| Local::now().date_naive());
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

pub fn local_month_string(date: Option<NaiveDate>) -> String {
    local_date_string(date)[..7].to_string()
}

/// `localDateString(new Date(Date.now() + days * 86400000))`：若干天后的本地日期。
pub fn local_date_string_days_from_now(days: i64) -> String {
    let later = Local::now() + TimeDelta::days(days);
    local_date_string(Some(later.date_naive()))
}

/// 备份文件名用的本地时间戳：`YYYYMMDD-HHMMSS`。
pub fn timestamp_for_file(now: Option<DateTime<Local>>) -> String {
    let now = now.unwrap_or_else(Local::now);
    format!(
        "{}-{:02}{:02}{:02}",
        local_date_string(Some(now.date_naive())).replace('-', ""),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// 等价于 JS 的 `new Date().toISOString()`（UTC、毫秒、Z 结尾）。
pub fn now_iso() -> String {
    iso_millis(Utc::now())
}

pub fn iso_millis(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn system_time_iso(time: SystemTime) -> String {
    iso_millis(DateTime::<Utc>::from(time))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("invoice-config-{tag}-{}-{}", std::process::id(), Utc::now().timestamp_nanos_opt().unwrap_or(0)));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn empty_env(home: &Path) -> ConfigEnv {
        ConfigEnv { default_home_dir: home.to_path_buf(), ..ConfigEnv::default() }
    }

    #[test]
    fn atomic_write_merges_fields_and_detects_corruption() {
        let dir = TempDir::new("write");
        let file = dir.0.join("config.json");
        assert_eq!(read_config_file_strict(&file).unwrap(), serde_json::json!({}));

        write_config_file(&serde_json::json!({ "dataDir": "moved-data" }), &file).unwrap();
        assert_eq!(read_config_file_strict(&file).unwrap()["dataDir"], "moved-data");

        write_config_file(&serde_json::json!({ "port": 9000 }), &file).unwrap();
        let merged = read_config_file_strict(&file).unwrap();
        assert_eq!(merged["dataDir"], "moved-data");
        assert_eq!(merged["port"], 9000);

        fs::write(&file, "{broken").unwrap();
        let err = read_config_file_strict(&file).unwrap_err();
        assert!(err.contains("不是合法 JSON"), "{err}");
        assert!(write_config_file(&serde_json::json!({ "dataDir": "x" }), &file).unwrap_err().contains("不是合法 JSON"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "{broken");
        let leftovers: Vec<_> = fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.ends_with(".tmp")).collect();
        assert_eq!(leftovers, Vec::<String>::new());
    }

    #[test]
    fn lenient_read_returns_empty_object_on_corruption() {
        let dir = TempDir::new("lenient");
        let file = dir.0.join("config.json");
        fs::write(&file, "[1, 2]").unwrap();
        assert_eq!(read_config_file(&file), serde_json::json!({}));
    }

    #[test]
    fn write_keeps_unknown_keys_and_is_indented_like_json_stringify() {
        let dir = TempDir::new("pretty");
        let file = dir.0.join("nested").join("config.json");
        write_config_file(&serde_json::json!({ "dataDir": "data", "custom": true }), &file).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(text, "{\n  \"dataDir\": \"data\",\n  \"custom\": true\n}\n");
    }

    #[test]
    fn config_precedence_env_over_file_over_default() {
        let dir = TempDir::new("precedence");
        let file = dir.0.join("config.json");
        write_config_file(&serde_json::json!({ "dataDir": "from-file", "maxUploadMB": 20, "autoBackup": false }), &file).unwrap();

        let config = load_config(&empty_env(&dir.0));
        assert_eq!(config.data_dir, lexical_normalize(&dir.0.join("from-file")));
        assert_eq!(config.db_path, lexical_normalize(&dir.0.join("from-file")).join(DB_FILENAME));
        assert_eq!(config.backup_dir, lexical_normalize(&dir.0.join("from-file")).join(BACKUP_DIRNAME));
        assert_eq!(config.config_file, lexical_normalize(&file));
        assert!(!config.auto_backup);
        assert_eq!(config.max_upload_mb, 20.0);
        assert_eq!(config.max_upload_bytes(), 20 * 1024 * 1024);
        assert_eq!(config.configured_data_dir.as_deref(), Some("from-file"));
        assert!(config.data_dir_configured);
        assert!(config.env_data_dir.is_none());

        let config = load_config(&ConfigEnv { invoice_data_dir: Some("/abs/override".into()), ..empty_env(&dir.0) });
        assert_eq!(config.data_dir, Path::new("/abs/override"));
        assert_eq!(config.env_data_dir.as_deref(), Some("/abs/override"));

        let config = load_config(&ConfigEnv {
            invoice_config: Some(dir.0.join("other.json").to_string_lossy().into_owned()),
            invoice_home: Some(dir.0.join("home2").to_string_lossy().into_owned()),
            invoice_auto_backup: Some("0".into()),
            ..ConfigEnv::default()
        });
        assert_eq!(config.config_file, lexical_normalize(&dir.0.join("other.json")));
        assert_eq!(config.home_dir, lexical_normalize(&dir.0.join("home2")));
        assert_eq!(config.data_dir, lexical_normalize(&dir.0.join("home2")).join("data"));
        assert!(!config.auto_backup);
        assert_eq!(config.max_upload_mb, 50.0);
        assert!(!config.data_dir_configured);
    }

    #[test]
    fn invalid_values_fall_back_to_defaults() {
        let dir = TempDir::new("defaults");
        let file = dir.0.join("config.json");
        // maxUploadMB 写成字符串 / 非正数 → 默认 50。
        write_config_file(&serde_json::json!({ "maxUploadMB": "50" }), &file).unwrap();
        assert_eq!(load_config(&empty_env(&dir.0)).max_upload_mb, 50.0);
        write_config_file(&serde_json::json!({ "maxUploadMB": -1 }), &file).unwrap();
        assert_eq!(load_config(&empty_env(&dir.0)).max_upload_mb, 50.0);
        let config = load_config(&ConfigEnv { invoice_max_upload_mb: Some("12.5".into()), ..empty_env(&dir.0) });
        assert_eq!(config.max_upload_mb, 12.5);
        let config = load_config(&ConfigEnv { invoice_max_upload_mb: Some("abc".into()), ..empty_env(&dir.0) });
        assert_eq!(config.max_upload_mb, 50.0);
        // 旧版遗留键（port / openBrowser / host）读取时被忽略。
        write_config_file(&serde_json::json!({ "port": 9000, "openBrowser": false, "host": "127.0.0.1" }), &file).unwrap();
        assert_eq!(load_config(&empty_env(&dir.0)).data_dir, lexical_normalize(&dir.0).join("data"));
    }

    #[test]
    fn default_data_dir_applies_only_when_data_dir_is_not_configured() {
        let dir = TempDir::new("default-data");
        let installed = ConfigEnv {
            default_data_dir: Some(PathBuf::from("/xdg/data/invoice-manager")),
            ..empty_env(&dir.0)
        };
        // 安装版：没有配置 dataDir 时，数据放系统数据目录；这不算“用户显式配置过”。
        let config = load_config(&installed);
        assert_eq!(config.data_dir, Path::new("/xdg/data/invoice-manager"));
        assert_eq!(config.db_path, Path::new("/xdg/data/invoice-manager").join(DB_FILENAME));
        assert!(!config.data_dir_configured);
        assert!(config.configured_data_dir.is_none());

        // 配置文件里写了 dataDir（相对路径）：仍相对基准目录解析，优先于默认数据目录。
        let file = dir.0.join("config.json");
        write_config_file(&serde_json::json!({ "dataDir": "from-file" }), &file).unwrap();
        let config = load_config(&installed);
        assert_eq!(config.data_dir, lexical_normalize(&dir.0.join("from-file")));
        assert!(config.data_dir_configured);

        // 环境变量仍然最高。
        let config = load_config(&ConfigEnv { invoice_data_dir: Some("/abs/override".into()), ..installed });
        assert_eq!(config.data_dir, Path::new("/abs/override"));
    }

    #[test]
    fn lexical_normalize_matches_node_semantics() {
        assert_eq!(lexical_normalize(Path::new("/a/./b/../c")), Path::new("/a/c"));
        assert_eq!(lexical_normalize(Path::new("/../a")), Path::new("/a"));
        assert_eq!(lexical_normalize(Path::new("/a/b/")), Path::new("/a/b/"));
        assert_eq!(lexical_normalize(Path::new("")), Path::new("."));
        assert_eq!(lexical_normalize(Path::new("home/../x")), Path::new("x"));
        assert_eq!(resolve_from_home("sub/../data", Path::new("/home/u")), Path::new("/home/u/data"));
        assert_eq!(resolve_from_home("/abs/data", Path::new("/home/u")), Path::new("/abs/data"));
    }

    #[test]
    fn date_helpers_format_like_node() {
        assert_eq!(local_date_string(Some(NaiveDate::from_ymd_opt(2026, 11, 29).unwrap())), "2026-11-29");
        assert_eq!(local_month_string(Some(NaiveDate::from_ymd_opt(2026, 1, 5).unwrap())), "2026-01");
        let local = Local.with_ymd_and_hms(2026, 11, 29, 22, 5, 47).unwrap();
        assert_eq!(timestamp_for_file(Some(local)), "20261129-220547");
        assert_eq!(now_iso().len(), 24);
        assert!(now_iso().ends_with('Z'));
        assert_eq!(local_date_string(None), local_date_string_days_from_now(0));
        assert_eq!(local_date_string_days_from_now(7), local_date_string(Some(Local::now().date_naive() + chrono::Days::new(7))));
    }
}
