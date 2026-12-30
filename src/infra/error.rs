use axum::{http::StatusCode, response::{IntoResponse, Response}, Json};
use serde_json::json;

#[derive(Debug)]
pub struct AppError {
    pub status: StatusCode,
    pub msg: String,
}

impl AppError {
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self { Self { status, msg: msg.into() } }
    pub fn bad(msg: impl Into<String>) -> Self { Self::new(StatusCode::BAD_REQUEST, msg) }
    pub fn unauthorized(msg: impl Into<String>) -> Self { Self::new(StatusCode::UNAUTHORIZED, msg) }
    pub fn forbidden(msg: impl Into<String>) -> Self { Self::new(StatusCode::FORBIDDEN, msg) }
    pub fn not_found(msg: impl Into<String>) -> Self { Self::new(StatusCode::NOT_FOUND, msg) }
    pub fn too_many(msg: impl Into<String>) -> Self { Self::new(StatusCode::TOO_MANY_REQUESTS, msg) }
    pub fn internal(msg: impl Into<String>) -> Self { Self::new(StatusCode::INTERNAL_SERVER_ERROR, msg) }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.msg }))).into_response()
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        match e {
            sqlx::Error::PoolTimedOut => AppError::new(StatusCode::SERVICE_UNAVAILABLE, "数据库连接超时：请确认到 192.168.14.130 PG 的隧道/转发处于开启状态"),
            other => AppError::new(StatusCode::SERVICE_UNAVAILABLE, format!("数据库连接异常: {other}")),
        }
    }
}
impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self { AppError::internal(format!("io error: {e}")) }
}
impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self { AppError::internal(format!("json error: {e}")) }
}
impl From<reqwest::Error> for AppError {
    fn from(e: reqwest::Error) -> Self { AppError::internal(format!("http upstream error: {e}")) }
}

pub type ApiResult<T> = Result<T, AppError>;
