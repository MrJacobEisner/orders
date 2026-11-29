//! Sock Shop orders service — Rust drop-in replacement for the Java/Spring Boot
//! implementation (same routes, JSON/HAL shapes and MongoDB document layout).

pub mod app;
pub mod config;
pub mod json;
pub mod metrics;
pub mod model;

pub use app::{router, AppState};
pub use config::Config;
