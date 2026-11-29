//! Prometheus instrumentation.
//!
//! `request_duration_seconds{service,method,path,status_code}` histogram with the
//! default buckets (0.005 ... 10 s), observed for every request that matched a
//! route (like the Java `HTTPMonitoringInterceptor`), except `/metrics` itself.

use std::time::Instant;

use axum::{
    extract::{MatchedPath, Request, State},
    http::header,
    middleware::Next,
    response::{IntoResponse, Response},
};
use prometheus::{Encoder, HistogramOpts, HistogramVec, Registry, TextEncoder};

pub const SERVICE_NAME: &str = "orders";

#[derive(Clone)]
pub struct Metrics {
    pub registry: Registry,
    pub request_duration: HistogramVec,
}

impl Metrics {
    pub fn new() -> Self {
        let registry = Registry::new();
        let request_duration = HistogramVec::new(
            HistogramOpts::new("request_duration_seconds", "Request duration in seconds."),
            &["service", "method", "path", "status_code"],
        )
        .expect("valid metric definition");
        registry
            .register(Box::new(request_duration.clone()))
            .expect("metric registered once");
        Metrics {
            registry,
            request_duration,
        }
    }

    pub fn render(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        TextEncoder::new()
            .encode(&self.registry.gather(), &mut buf)
            .expect("encoding metrics to memory cannot fail");
        buf
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

/// Route-layer middleware recording request durations.
pub async fn track(State(metrics): State<Metrics>, req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    let path = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_string());
    let resp = next.run(req).await;
    let elapsed = start.elapsed();
    if let Some(path) = path.filter(|p| p != "/metrics") {
        let status = resp.status().as_u16().to_string();
        metrics
            .request_duration
            .with_label_values(&[SERVICE_NAME, method.as_str(), &path, &status])
            .observe(elapsed.as_secs_f64());
        tracing::debug!(%method, %path, %status, elapsed_ms = elapsed.as_millis() as u64, "request");
    }
    resp
}

pub async fn handler(State(metrics): State<Metrics>) -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            TextEncoder::new().format_type().to_string(),
        )],
        metrics.render(),
    )
}
