//! Prometheus metrics matching the Java `HTTPMonitoringInterceptor`.

use prometheus::{Encoder, HistogramOpts, HistogramVec, Registry, TextEncoder};

pub struct Metrics {
    registry: Registry,
    request_duration: HistogramVec,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        let registry = Registry::new();
        // Default buckets (.005 .. 10) are the same as the Java simpleclient's.
        let request_duration = HistogramVec::new(
            HistogramOpts::new("request_duration_seconds", "Request duration in seconds."),
            &["service", "method", "route", "status_code"],
        )
        .expect("valid histogram");
        registry
            .register(Box::new(request_duration.clone()))
            .expect("register histogram");
        #[cfg(target_os = "linux")]
        {
            let pc = prometheus::process_collector::ProcessCollector::for_self();
            let _ = registry.register(Box::new(pc));
        }
        Metrics { registry, request_duration }
    }

    pub fn observe(&self, service: &str, method: &str, route: &str, status: u16, seconds: f64) {
        self.request_duration
            .with_label_values(&[service, method, route, &status.to_string()])
            .observe(seconds);
    }

    pub fn render(&self) -> String {
        let mut buf = Vec::new();
        TextEncoder::new()
            .encode(&self.registry.gather(), &mut buf)
            .expect("encode metrics");
        String::from_utf8(buf).expect("metrics are UTF-8")
    }
}

/// Route label as reported by the Java service, whose interceptor reports
/// the Spring MVC / Spring Data REST mapping pattern rather than the path.
/// `/metrics` (a plain servlet in Java) is not recorded.
pub fn route_label(path: &str) -> Option<&'static str> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return Some("/");
    }
    let segments: Vec<&str> = trimmed.split('/').collect();
    match segments.as_slice() {
        ["metrics"] => None,
        ["health"] => Some("/health"),
        ["orders"] => Some("/orders"),
        [_] => Some("/{repository}"),
        [_, _] => Some("/{repository}/{id}"),
        [_, _, _] => Some("/{repository}/{id}/{property}"),
        [_, _, _, _] => Some("/{repository}/{id}/{property}/{propertyId}"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_match_java_patterns() {
        assert_eq!(route_label("/orders"), Some("/orders"));
        assert_eq!(route_label("/orders/abc"), Some("/{repository}/{id}"));
        assert_eq!(route_label("/orders/search"), Some("/{repository}/{id}"));
        assert_eq!(
            route_label("/orders/search/customerId"),
            Some("/{repository}/{id}/{property}")
        );
        assert_eq!(route_label("/health"), Some("/health"));
        assert_eq!(route_label("/metrics"), None);
    }
}
