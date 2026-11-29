//! Spring Boot style error responses (`DefaultErrorAttributes`).

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

pub const HAL_JSON_UTF8: &str = "application/hal+json;charset=UTF-8";
pub const JSON_UTF8: &str = "application/json;charset=UTF-8";

#[derive(Serialize)]
struct ErrorBody<'a> {
    timestamp: i64,
    status: u16,
    error: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    exception: Option<&'a str>,
    message: &'a str,
    path: &'a str,
}

pub fn spring_error(
    status: StatusCode,
    exception: Option<&str>,
    message: Option<&str>,
    path: &str,
    content_type: &'static str,
) -> Response {
    let body = ErrorBody {
        timestamp: chrono::Utc::now().timestamp_millis(),
        status: status.as_u16(),
        error: status.canonical_reason().unwrap_or(""),
        exception,
        message: message.unwrap_or("No message available"),
        path,
    };
    let json = serde_json::to_string(&body).expect("error body serializes");
    (status, [(header::CONTENT_TYPE, content_type)], json).into_response()
}
