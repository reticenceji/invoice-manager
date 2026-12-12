//! Tauri 命令：前端 `invoke` 调用的入口（对应 Node 版 `src/http.mjs` 的监听入口）。
//!
//! 应用不再监听任何网络端口：前端与后端只通过 Tauri 的进程内通道通信。
//!
//! - `api_request`：与旧 REST 接口一一对应的通用入口（method + path + JSON body）。
//! - `upload_attachment`：附件的原始二进制上传。
//! - `attachment_data`：读取附件字节（预览用）。
//! - 导出 / 保存附件：在 Rust 侧弹出系统“另存为”对话框并写文件。
//! - `relaunch`：重启应用（修改数据目录后生效）。
//!
//! 所有命令都声明为 `async fn`：Tauri 会把它们放到异步运行时上执行，
//! 这样既不会卡住界面，也允许在命令里调用对话框的阻塞接口。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use percent_encoding::percent_decode_str;
use serde::Deserialize;
use serde_json::Value;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::config;
use crate::error::{not_found, AppError, AppResult};
use crate::host::{FileFilter, HostServices};
use crate::repo::Repo;
use crate::router;

/// 应用共享状态：数据库访问层、运行配置与启动时间。
pub struct AppState {
    pub repo: Mutex<Repo>,
    pub config: config::Config,
    pub started_at: std::time::Instant,
}

/// 用 Tauri 的对话框 / 打开目录插件实现宿主能力。
struct TauriHost {
    app: AppHandle,
}

impl HostServices for TauriHost {
    fn pick_directory(&self, initial_dir: Option<&Path>, title: &str) -> AppResult<Option<PathBuf>> {
        let mut builder = self.app.dialog().file().set_title(title);
        if let Some(dir) = initial_dir {
            builder = builder.set_directory(dir);
        }
        // blocking_* 不能在主线程调用；命令是 async 的，这里运行在异步运行时线程上。
        Ok(builder.blocking_pick_folder().and_then(|picked| picked.into_path().ok()))
    }

    fn open_path(&self, path: &Path) -> AppResult<()> {
        self.app
            .opener()
            .open_path(path.to_string_lossy().into_owned(), None::<&str>)
            .map_err(|err| AppError::new(format!("无法打开目录：{err}"), 500, "open_failed"))
    }

    fn save_file(&self, default_name: &str, filters: &[FileFilter]) -> AppResult<Option<PathBuf>> {
        let mut builder = self.app.dialog().file().set_title("保存文件").set_file_name(default_name);
        for filter in filters {
            let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
            builder = builder.add_filter(&filter.name, &extensions);
        }
        Ok(builder.blocking_save_file().and_then(|picked| picked.into_path().ok()))
    }
}

fn lock_repo(state: &AppState) -> AppResult<MutexGuard<'_, Repo>> {
    state
        .repo
        .lock()
        .map_err(|_| AppError::new("应用状态异常，请重启应用", 500, "state_poisoned"))
}

/// 在持有数据库锁的情况下执行一段路由调用。
fn with_context<T>(
    state: &AppState,
    app: &AppHandle,
    body: impl FnOnce(router::ApiContext<'_>) -> AppResult<T>,
) -> AppResult<T> {
    let repo = lock_repo(state)?;
    let host = TauriHost { app: app.clone() };
    body(router::ApiContext {
        repo: &repo,
        config: &state.config,
        version: config::VERSION,
        host: &host,
        started_at: state.started_at,
    })
}

/// `decodeURIComponent`：不是合法的 UTF-8 百分号编码时退回原字符串。
fn decode_uri_component(value: &str) -> String {
    match percent_decode_str(value).decode_utf8() {
        Ok(decoded) => decoded.into_owned(),
        Err(_) => value.to_string(),
    }
}

#[derive(Debug, Deserialize)]
pub struct ApiRequest {
    pub method: String,
    /// 路径，可带查询串，例如 `/api/search?q=发票`。
    pub path: String,
    #[serde(default)]
    pub body: Option<Value>,
}

/// 与旧 REST 接口等价的通用请求。成功时返回接口的 JSON，失败时以 AppError reject。
#[tauri::command]
pub async fn api_request(
    app: AppHandle,
    state: State<'_, AppState>,
    req: ApiRequest,
) -> Result<Value, AppError> {
    with_context(&state, &app, |ctx| {
        ctx.handle(&req.method, &req.path, req.body).map(|response| response.body)
    })
}

/// 上传附件。文件内容作为原始请求体发送；目标路径、文件名、MIME 放在请求头里
/// （`X-Path`、`X-Filename`、`X-Mime`；没有 `X-Mime` 时退回 `Content-Type`）。
#[tauri::command]
pub async fn upload_attachment(
    app: AppHandle,
    state: State<'_, AppState>,
    request: tauri::ipc::Request<'_>,
) -> Result<Value, AppError> {
    let headers = request.headers();
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let path = header("x-path");
    let filename = decode_uri_component(&header("x-filename"));
    // IPC 对二进制请求体固定使用 application/octet-stream，真正的类型由前端放在 X-Mime 里。
    let mime_header = header("x-mime");
    let mime = if mime_header.is_empty() {
        header("content-type")
    } else {
        decode_uri_component(&mime_header)
    };
    let data = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.clone(),
        // 没有按二进制发送时视为空内容，由路由层给出“附件内容为空”。
        tauri::ipc::InvokeBody::Json(_) => Vec::new(),
    };
    with_context(&state, &app, |ctx| {
        ctx.upload_attachment(&path, &filename, &mime, data).map(|response| response.body)
    })
}

/// 读取附件内容（原始字节）。
#[tauri::command]
pub async fn attachment_data(
    state: State<'_, AppState>,
    id: String,
) -> Result<tauri::ipc::Response, AppError> {
    let repo = lock_repo(&state)?;
    let attachment = repo.get_attachment(&id)?.ok_or_else(|| not_found("附件不存在"))?;
    Ok(tauri::ipc::Response::new(attachment.data))
}

/// 用系统“另存为”对话框保存附件原文件。
#[tauri::command]
pub async fn save_attachment(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    filename: String,
) -> Result<Value, AppError> {
    with_context(&state, &app, |ctx| ctx.save_attachment(&id, &filename))
}

#[tauri::command]
pub async fn export_csv(app: AppHandle, state: State<'_, AppState>, query: String) -> Result<Value, AppError> {
    with_context(&state, &app, |ctx| ctx.export_csv(&query))
}

#[tauri::command]
pub async fn export_reimburse_summary_csv(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Value, AppError> {
    with_context(&state, &app, |ctx| ctx.export_reimburse_summary_csv(&project_id))
}

#[tauri::command]
pub async fn export_project_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Value, AppError> {
    with_context(&state, &app, |ctx| ctx.export_project_pdf(&project_id))
}

/// 重启应用（修改数据目录后需要重启才生效）。
#[tauri::command]
pub async fn relaunch(app: AppHandle) {
    app.restart()
}

/// 设置页面缩放（Ctrl + = / - / 0）。1.0 为 100%，WebView 会按新比例重新排版文字，
/// 所以放大后文字依然清晰（设置项保存在前端的 localStorage 里）。
#[tauri::command]
pub async fn set_zoom(window: tauri::WebviewWindow, level: f64) -> AppResult<()> {
    let level = level.clamp(0.5, 3.0);
    window
        .set_zoom(level)
        .map_err(|err| AppError::new(format!("设置缩放失败：{err}"), 500, "zoom_failed"))
}
