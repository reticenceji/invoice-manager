//! 路由层需要宿主程序提供的系统能力：目录选择、另存为、打开目录。
//!
//! 抽成 trait 是为了让路由层（`router.rs`）不依赖 tauri，可以脱离窗口单独测试；
//! 真实实现（Tauri 的对话框与打开目录插件）在 `commands.rs` 里。

use std::path::{Path, PathBuf};

use crate::error::AppResult;

/// “另存为”对话框里的文件类型过滤器。
#[derive(Debug, Clone)]
pub struct FileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

impl FileFilter {
    pub fn new(name: &str, extensions: &[&str]) -> Self {
        Self {
            name: name.to_string(),
            extensions: extensions.iter().map(|ext| ext.to_string()).collect(),
        }
    }
}

pub trait HostServices: Send + Sync {
    /// 系统目录选择对话框；用户取消时返回 None。
    fn pick_directory(&self, initial_dir: Option<&Path>, title: &str) -> AppResult<Option<PathBuf>>;

    /// 用系统文件管理器打开目录或文件。
    fn open_path(&self, path: &Path) -> AppResult<()>;

    /// “另存为”对话框；用户取消时返回 None。
    fn save_file(&self, default_name: &str, filters: &[FileFilter]) -> AppResult<Option<PathBuf>>;
}
