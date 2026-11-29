//! Sock Shop `orders` service.
//!
//! Wire-compatible Rust replacement for the Spring Boot / Spring Data REST
//! implementation: same HTTP API (including HAL shapes and Jackson-style
//! pretty printing), same MongoDB document layout, same downstream calls.

pub mod config;
pub mod downstream;
pub mod error;
pub mod handlers;
pub mod json;
pub mod metrics;
pub mod model;
pub mod mongo;
pub mod store;

pub use handlers::{router, AppState};
