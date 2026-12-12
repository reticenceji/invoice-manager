//! 测试辅助：临时数据库与示例数据。对应 Node 版 `tests/helpers.mjs`。
//!
//! 每个测试用例用独立的临时目录，结束时关闭数据库并删除目录。
#![allow(dead_code)]

/// 概览汇总里相对 1.x 有意改动的字段（见 tests/parity_api.rs）。
pub mod dashboard_delta;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use invoice_manager::db::open_database;
use invoice_manager::repo::Repo;

pub const DEFAULT_MAX_UPLOAD_BYTES: i64 = 50 * 1024 * 1024;

pub struct TempDb {
    pub dir: PathBuf,
    pub db_path: PathBuf,
    /// `Option` 只是为了能在删除目录前先关闭连接。
    repo: Option<Repo>,
}

impl TempDb {
    pub fn new(tag: &str, max_upload_bytes: i64) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("invoice-test-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        let db_path = dir.join("invoice-manager.db");
        let conn = open_database(&db_path).expect("打开临时数据库");
        let repo = Repo::new(conn, db_path.clone(), dir.join("backups"), max_upload_bytes);
        Self { dir, db_path, repo: Some(repo) }
    }

    pub fn default(tag: &str) -> Self {
        Self::new(tag, DEFAULT_MAX_UPLOAD_BYTES)
    }

    pub fn repo(&self) -> &Repo {
        self.repo.as_ref().expect("数据库已关闭")
    }

    /// 关闭数据库并删除临时目录；Drop 时也会自动调用。
    pub fn cleanup(&mut self) {
        self.repo = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// 对应 `seedProject`：建一个示例项目。
pub fn seed_project(repo: &Repo) -> Value {
    seed_project_with(repo, &json!({}))
}

/// 建示例项目，并用 `overrides` 覆盖默认字段。
pub fn seed_project_with(repo: &Repo, overrides: &Value) -> Value {
    let mut data = json!({
        "name": "杭州浙大出差",
        "start_date": "2026-11-10",
        "end_date": "2026-11-12",
        "content": "参加浙江大学实验室合作会议，往返杭州。",
    });
    if let (Some(fields), Some(extra)) = (data.as_object_mut(), overrides.as_object()) {
        for (key, value) in extra {
            fields.insert(key.clone(), value.clone());
        }
    }
    repo.create_project(&data).expect("创建示例项目")
}

/// 测试用的最小 base64 解码（不为此引入依赖）。
pub fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0u8);
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            other => panic!("unexpected base64 byte: {other}"),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    out
}
