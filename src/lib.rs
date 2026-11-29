//! Sock Shop `orders` service.
//!
//! A Rust port of the Spring Boot `orders` service: it accepts orders made of
//! links to a customer, address, card (user service) and cart items (carts
//! service), authorises payment, requests shipping and stores the order in
//! MongoDB, exposing the same Spring Data REST (HAL) resources as before.

pub mod config;
pub mod error;
pub mod http;
pub mod json;
pub mod metrics;
pub mod model;
pub mod orders;
pub mod store;
pub mod views;

use std::sync::Arc;

pub use config::Config;
pub use store::Store;

/// Content type used by Spring Data REST responses.
pub const HAL_JSON: &str = "application/hal+json;charset=UTF-8";
/// Content type used by plain Spring MVC JSON responses.
pub const JSON_UTF8: &str = "application/json;charset=UTF-8";

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub store: Store,
    pub http: reqwest::Client,
    pub metrics: metrics::Metrics,
}

impl AppState {
    pub fn new(config: Config, store: Store) -> Result<Self, reqwest::Error> {
        let http = http_client(&config)?;
        Ok(AppState {
            config: Arc::new(config),
            store,
            http,
            metrics: metrics::Metrics::new(),
        })
    }
}

/// HTTP client for upstream calls. Like the Java `RestTemplate`, it ignores
/// `HTTP_PROXY`-style variables and only uses `PROXY_HOST`/`PROXY_PORT`.
pub fn http_client(config: &Config) -> Result<reqwest::Client, reqwest::Error> {
    let mut b = reqwest::Client::builder()
        .user_agent(concat!("orders/", env!("CARGO_PKG_VERSION")))
        .no_proxy();
    if let Some(p) = &config.proxy {
        b = b.proxy(reqwest::Proxy::all(p)?);
    }
    b.build()
}

/// Build the HTTP application.
pub fn app(state: AppState) -> axum::Router {
    http::router(state)
}
