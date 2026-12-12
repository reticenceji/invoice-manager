//! 业务错误：携带状态码与机器可读 code，前端直接展示 message。
//!
//! 对应 Node 版 `src/errors.mjs`。Tauri 命令返回 `Err(AppError)` 时，
//! 前端 `invoke` 得到的 rejection 就是这里的 JSON：`{ status, code, message }`。

use serde::Serialize;
use std::fmt;

/// 未预期错误的对外文案（真实原因输出到 stderr）。
pub const INTERNAL_ERROR_MESSAGE: &str = "应用内部错误，请重试；如反复出现请查看日志";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(message: impl Into<String>, status: u16, code: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
        }
    }

    /// 未预期错误：把真实原因写到 stderr，对外只给通用文案。
    pub fn internal(context: &str, err: impl fmt::Display) -> Self {
        eprintln!("[内部错误] {context}: {err}");
        Self::new(INTERNAL_ERROR_MESSAGE, 500, "internal_error")
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

pub fn bad_request(message: impl Into<String>) -> AppError {
    AppError::new(message, 400, "bad_request")
}

pub fn bad_request_with_code(message: impl Into<String>, code: impl Into<String>) -> AppError {
    AppError::new(message, 400, code)
}

pub fn not_found(message: impl Into<String>) -> AppError {
    AppError::new(message, 404, "not_found")
}

pub fn conflict(message: impl Into<String>) -> AppError {
    AppError::new(message, 409, "conflict")
}

/// 请求体超过大小限制（原 HTTP 413）。
pub fn payload_too_large(message: impl Into<String>) -> AppError {
    AppError::new(message, 413, "payload_too_large")
}

/// 请求内容不是 JSON 对象（原 HTTP 400 invalid_json）。
pub fn invalid_json() -> AppError {
    AppError::new("请求内容不是合法的 JSON 对象", 400, "invalid_json")
}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        AppError::internal("数据库", err)
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        AppError::internal("文件系统", err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_carry_status_and_code() {
        let err = bad_request("名字不能为空");
        assert_eq!((err.status, err.code.as_str()), (400, "bad_request"));
        assert_eq!(not_found("项目不存在").status, 404);
        assert_eq!(conflict("被引用").status, 409);
        assert_eq!(payload_too_large("太大").code, "payload_too_large");
        assert_eq!(invalid_json().message, "请求内容不是合法的 JSON 对象");
        assert_eq!(AppError::new("x", 418, "teapot").to_string(), "x");
    }

    #[test]
    fn serializes_to_the_shape_the_frontend_reads() {
        let json = serde_json::to_value(bad_request_with_code("消息", "some_code")).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "status": 400, "code": "some_code", "message": "消息" })
        );
    }

    #[test]
    fn db_errors_become_generic_internal_errors() {
        let err: AppError = rusqlite::Error::InvalidQuery.into();
        assert_eq!((err.status, err.code.as_str()), (500, "internal_error"));
        assert_eq!(err.message, INTERNAL_ERROR_MESSAGE);
    }
}
