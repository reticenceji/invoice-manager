//! 发票报销管家：Tauri 2 桌面应用入口。
//!
//! 启动流程与 Node 版 `server.mjs` 对应：加载配置 → 打开数据库 → 自动备份 → 显示窗口。
//! 区别是不再监听端口，也不需要 Node.js 运行时。

pub mod chinese_amount;
pub mod commands;
pub mod config;
pub mod csv;
pub mod db;
pub mod error;
pub mod host;
pub mod jscompat;
pub mod jpeg;
pub mod material;
pub mod pdf_export;
pub mod repo;
pub mod router;
pub mod validate;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use tauri::Manager;
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use crate::commands::AppState;
use crate::error::AppResult;

const MAIN_WINDOW: &str = "main";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // 已有实例在运行时，聚焦它的窗口并退出，避免两个进程同时写同一个数据文件
        // （对应 Node 版检测端口被占用时打开已有实例页面的行为）。
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::api_request,
            commands::upload_attachment,
            commands::attachment_data,
            commands::save_attachment,
            commands::export_csv,
            commands::export_reimburse_summary_csv,
            commands::export_project_pdf,
            commands::relaunch,
            commands::set_zoom,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            match open_app_state(&handle) {
                Ok(state) => {
                    app.manage(state);
                    if let Some(window) = handle.get_webview_window(MAIN_WINDOW) {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
                Err((db_path, err)) => show_startup_error(&handle, &db_path, &err),
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// 没有设置环境变量时使用的默认位置：(配置文件的基准目录, 未配置 dataDir 时的默认数据目录)。
///
/// - 便携模式：程序所在目录可写时，配置和数据就放在它旁边（与旧版的“程序目录”一致）。
/// - 安装版：程序目录不可写，配置放系统配置目录（Linux 为 ~/.config/<identifier>），
///   未指定数据目录时数据放系统数据目录下的 data（Linux 为 ~/.local/share/<identifier>/data，
///   与同目录下 WebKit 自己的缓存目录分开）。
#[cfg(not(debug_assertions))]
fn default_dirs(app: &tauri::AppHandle) -> (PathBuf, Option<PathBuf>) {
    use tauri::Manager;

    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        if dir_is_writable(&dir) {
            return (config::lexical_normalize(&dir), None);
        }
    }
    let config_dir = app
        .path()
        .app_config_dir()
        .map(|dir| config::lexical_normalize(&dir))
        .unwrap_or_else(|_| PathBuf::from("."));
    let data_dir = app.path().app_data_dir().ok().map(|dir| {
        // Windows 上系统数据目录本身已以 data 结尾，不再套一层。
        if cfg!(windows) {
            config::lexical_normalize(&dir)
        } else {
            config::lexical_normalize(&dir.join("data"))
        }
    });
    (config_dir, data_dir)
}

#[cfg(debug_assertions)]
fn default_dirs(_app: &tauri::AppHandle) -> (PathBuf, Option<PathBuf>) {
    // 开发构建：仓库根目录，沿用旧的 ./config.json 与 data/。
    (config::lexical_normalize(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..")), None)
}

#[cfg(not(debug_assertions))]
fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".invoice-write-test-{}", std::process::id()));
    let writable = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    writable
}

/// 打开数据库并准备运行状态；失败时返回（数据文件路径，错误）供启动失败对话框使用。
fn open_app_state(app: &tauri::AppHandle) -> Result<AppState, (PathBuf, error::AppError)> {
    let (home_dir, default_data_dir) = default_dirs(app);
    let env = config::ConfigEnv {
        default_data_dir,
        ..config::ConfigEnv::from_process(home_dir)
    };
    let config = config::load_config(&env);
    let db_path = config.db_path.clone();
    let result = (|| -> AppResult<AppState> {
        let conn = db::open_database(&config.db_path)?;
        let repo = repo::Repo::new(
            conn,
            config.db_path.clone(),
            config.backup_dir.clone(),
            config.max_upload_bytes(),
        );
        // 启动时距离上次备份超过 24 小时就自动备份一次（只备份有数据的情况）。
        if config.auto_backup && !repo.list_projects(None, None)?.is_empty() {
            match repo.maybe_auto_backup() {
                Ok(Some(created)) => eprintln!("[备份] 已自动备份：{}", created.file.display()),
                Ok(None) => {}
                Err(err) => eprintln!("[备份] 自动备份失败：{}", err.message),
            }
        }
        Ok(AppState { repo: Mutex::new(repo), config, started_at: Instant::now() })
    })();
    result.map_err(|err| (db_path, err))
}

/// 启动失败时用原生对话框说明原因（没有控制台可看），关闭对话框后退出。
fn show_startup_error(app: &tauri::AppHandle, db_path: &Path, err: &error::AppError) {
    eprintln!("[启动失败] {}", err.message);
    app.dialog()
        .message(format!(
            "无法打开数据文件：\n{}\n\n{}\n\n请确认该文件没有被其他程序占用；如果文件已经损坏，\n请把数据目录下 backups 文件夹里的某个备份复制过来覆盖它。",
            db_path.display(),
            err.message
        ))
        .title("发票报销管家：启动失败")
        .kind(MessageDialogKind::Error)
        .show(|_| std::process::exit(1));
}
