//! Runtime configuration, read from environment variables.
//!
//! Defaults mirror the Spring Boot service (`application.properties` and
//! `OrdersConfigurationProperties`), except that the listen port defaults to 80
//! (the Java image always started with `--port=80`).

use std::time::Duration;

/// Default MongoDB database used by the Java service (`mongodb://orders-db:27017/data`).
pub const DEFAULT_DATABASE: &str = "data";

#[derive(Clone, Debug)]
pub struct Config {
    /// TCP port to listen on (`PORT`, default 80).
    pub port: u16,
    /// MongoDB connection string (`MONGO_URI`, or built from `DB`).
    pub mongo_uri: String,
    /// Payment authorisation endpoint (`PAYMENT_URL`).
    pub payment_url: String,
    /// Shipping endpoint (`SHIPPING_URL`).
    pub shipping_url: String,
    /// Per-call timeout for upstream calls (`HTTP_TIMEOUT`, seconds, default 5).
    pub http_timeout: Duration,
    /// Optional explicit HTTP proxy for upstream calls (`PROXY_HOST` + `PROXY_PORT`).
    pub proxy: Option<String>,
}

impl Config {
    /// Build the configuration from the process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Build the configuration from an arbitrary lookup function (used by tests).
    pub fn from_lookup<F>(get: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let get = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        let port = get("PORT").and_then(|p| p.parse().ok()).unwrap_or(80);

        let mongo_uri = get("MONGO_URI").unwrap_or_else(|| {
            let host = get("DB").unwrap_or_else(|| "orders-db".to_string());
            let host = if host.contains(':') {
                host
            } else {
                format!("{host}:27017")
            };
            format!("mongodb://{host}/{DEFAULT_DATABASE}")
        });

        let domain = get("DOMAIN").map(|d| format!(".{d}")).unwrap_or_default();
        let payment_url =
            get("PAYMENT_URL").unwrap_or_else(|| format!("http://payment{domain}/paymentAuth"));
        let shipping_url =
            get("SHIPPING_URL").unwrap_or_else(|| format!("http://shipping{domain}/shipping"));

        let http_timeout = get("HTTP_TIMEOUT")
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|t| t.is_finite() && *t > 0.0)
            .map(Duration::from_secs_f64)
            .unwrap_or(Duration::from_secs(5));

        let proxy = match (get("PROXY_HOST"), get("PROXY_PORT")) {
            (Some(h), Some(p)) => Some(format!("http://{h}:{p}")),
            _ => None,
        };

        Config {
            port,
            mongo_uri,
            payment_url,
            shipping_url,
            http_timeout,
            proxy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(vars: &[(&str, &str)]) -> Config {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| map.get(k).cloned())
    }

    #[test]
    fn defaults_match_java_service() {
        let c = cfg(&[]);
        assert_eq!(c.port, 80);
        assert_eq!(c.mongo_uri, "mongodb://orders-db:27017/data");
        assert_eq!(c.payment_url, "http://payment/paymentAuth");
        assert_eq!(c.shipping_url, "http://shipping/shipping");
        assert_eq!(c.http_timeout, Duration::from_secs(5));
        assert!(c.proxy.is_none());
    }

    #[test]
    fn domain_is_appended_like_java() {
        let c = cfg(&[("DOMAIN", "sock-shop.svc.cluster.local")]);
        assert_eq!(
            c.payment_url,
            "http://payment.sock-shop.svc.cluster.local/paymentAuth"
        );
        assert_eq!(
            c.shipping_url,
            "http://shipping.sock-shop.svc.cluster.local/shipping"
        );
    }

    #[test]
    fn overrides() {
        let c = cfg(&[
            ("PORT", "8082"),
            ("DB", "mongo.local"),
            ("PAYMENT_URL", "http://p:1/x"),
            ("SHIPPING_URL", "http://s:2/y"),
            ("HTTP_TIMEOUT", "0.5"),
            ("PROXY_HOST", "proxy"),
            ("PROXY_PORT", "3128"),
        ]);
        assert_eq!(c.port, 8082);
        assert_eq!(c.mongo_uri, "mongodb://mongo.local:27017/data");
        assert_eq!(c.payment_url, "http://p:1/x");
        assert_eq!(c.shipping_url, "http://s:2/y");
        assert_eq!(c.http_timeout, Duration::from_millis(500));
        assert_eq!(c.proxy.as_deref(), Some("http://proxy:3128"));

        let c = cfg(&[("DB", "db:27018"), ("MONGO_URI", "")]);
        assert_eq!(c.mongo_uri, "mongodb://db:27018/data");
        let c = cfg(&[("MONGO_URI", "mongodb://x:1/other"), ("DB", "ignored")]);
        assert_eq!(c.mongo_uri, "mongodb://x:1/other");
    }
}
