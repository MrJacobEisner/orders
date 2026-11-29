//! Error responses in the Spring Boot `BasicErrorController` format:
//!
//! ```json
//! {"timestamp":1795912467497,"status":406,"error":"Not Acceptable",
//!  "exception":"works.weave.socks.orders.controllers.OrdersController$PaymentDeclinedException",
//!  "message":"Payment declined: amount exceeds 100.00","path":"/orders"}
//! ```

use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;

use crate::HAL_JSON;

pub const PAYMENT_DECLINED: &str =
    "works.weave.socks.orders.controllers.OrdersController$PaymentDeclinedException";
pub const INVALID_ORDER: &str =
    "works.weave.socks.orders.controllers.OrdersController$InvalidOrderException";
pub const ILLEGAL_STATE: &str = "java.lang.IllegalStateException";
pub const NOT_READABLE: &str = "org.springframework.http.converter.HttpMessageNotReadableException";

pub const MSG_TIMEOUT: &str = "Unable to create order due to timeout from one of the services.";
pub const MSG_IO: &str = "Unable to create order due to unspecified IO error.";

#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: StatusCode,
    pub exception: &'static str,
    pub message: String,
    /// Detail for logs only (never sent to clients).
    pub cause: Option<String>,
}

impl ApiError {
    pub fn new(status: StatusCode, exception: &'static str, message: impl Into<String>) -> Self {
        ApiError {
            status,
            exception,
            message: message.into(),
            cause: None,
        }
    }

    pub fn with_cause(mut self, cause: impl std::fmt::Display) -> Self {
        self.cause = Some(cause.to_string());
        self
    }

    /// `PaymentDeclinedException` -> 406.
    pub fn payment_declined(message: Option<String>) -> Self {
        Self::new(
            StatusCode::NOT_ACCEPTABLE,
            PAYMENT_DECLINED,
            message.unwrap_or_else(|| "No message available".to_string()),
        )
    }

    /// `InvalidOrderException` -> 406.
    pub fn invalid_order() -> Self {
        Self::new(
            StatusCode::NOT_ACCEPTABLE,
            INVALID_ORDER,
            "Invalid order request. Order requires customer, address, card and items.",
        )
    }

    /// A timed out upstream call -> 500.
    pub fn timeout() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ILLEGAL_STATE,
            MSG_TIMEOUT,
        )
    }

    /// Any other upstream failure (connection error, non-2xx, bad body) -> 500.
    pub fn io(cause: impl std::fmt::Display) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, ILLEGAL_STATE, MSG_IO).with_cause(cause)
    }

    /// Malformed request body -> 400.
    pub fn not_readable(detail: impl std::fmt::Display) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            NOT_READABLE,
            format!("Could not read document: {detail}"),
        )
    }
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    timestamp: i64,
    status: u16,
    error: &'a str,
    exception: &'a str,
    message: &'a str,
    path: &'a str,
}

impl ApiError {
    pub fn into_response_for(self, path: &str) -> Response {
        if self.status.is_server_error() {
            tracing::error!(status = %self.status, message = %self.message, cause = ?self.cause, "request failed");
        } else {
            tracing::warn!(status = %self.status, message = %self.message, cause = ?self.cause, "request rejected");
        }
        let body = ErrorBody {
            timestamp: chrono::Utc::now().timestamp_millis(),
            status: self.status.as_u16(),
            error: self.status.canonical_reason().unwrap_or(""),
            exception: self.exception,
            message: &self.message,
            path,
        };
        let json = serde_json::to_vec(&body).unwrap_or_default();
        (self.status, [(header::CONTENT_TYPE, HAL_JSON)], json).into_response()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        self.into_response_for("/orders")
    }
}
