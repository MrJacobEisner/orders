//! Prometheus metrics (`/metrics`), matching the Java service's
//! `http_request_duration_seconds{service,method,path,status_code}` histogram.

use std::time::Instant;

use axum::{
    extract::{MatchedPath, Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};
use prometheus::{Encoder, HistogramOpts, HistogramVec, Registry, TextEncoder};

use crate::app::AppState;

#[derive(Clone)]
pub struct Metrics {
    pub registry: Registry,
    pub request_latency: HistogramVec,
}

impl Metrics {
    pub fn new() -> Metrics {
        let registry = Registry::new();
        let request_latency = HistogramVec::new(
            HistogramOpts::new(
                "http_request_duration_seconds",
                "Request duration in seconds.",
            ),
            &["service", "method", "path", "status_code"],
        )
        .expect("valid histogram");
        registry
            .register(Box::new(request_latency.clone()))
            .expect("register histogram");
        #[cfg(target_os = "linux")]
        {
            let pc = prometheus::process_collector::ProcessCollector::for_self();
            let _ = registry.register(Box::new(pc));
        }
        Metrics {
            registry,
            request_latency,
        }
    }

    pub fn render(&self) -> String {
        let mut buf = Vec::new();
        let _ = TextEncoder::new().encode(&self.registry.gather(), &mut buf);
        String::from_utf8(buf).unwrap_or_default()
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Metrics::new()
    }
}

/// Route-level middleware: observes latency labelled with the matched route
/// pattern (unmatched requests are not recorded, like the Java interceptor).
pub async fn track(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().to_string();
    let path = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_string());
    let resp = next.run(req).await;
    if let Some(path) = path {
        state
            .metrics
            .request_latency
            .with_label_values(&[
                "orders",
                method.as_str(),
                path.as_str(),
                resp.status().as_str(),
            ])
            .observe(start.elapsed().as_secs_f64());
    }
    resp
}

pub async fn handler(State(state): State<AppState>) -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4;charset=utf-8",
        )],
        state.metrics.render(),
    )
}
