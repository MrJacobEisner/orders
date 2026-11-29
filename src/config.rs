use std::time::Duration;

/// Runtime configuration, read from environment variables.
#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub mongo_uri: String,
    pub payment_url: String,
    pub shipping_url: String,
    pub http_timeout: Duration,
    pub mongo_timeout: Duration,
    pub proxy: Option<String>,
    pub service_name: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let var = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let seconds = |k: &str, default: u64| {
            var(k)
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| *v > 0.0)
                .map(Duration::from_secs_f64)
                .unwrap_or(Duration::from_secs(default))
        };

        let port = var("PORT").and_then(|p| p.parse().ok()).unwrap_or(80);

        // Java: spring.data.mongodb.uri=mongodb://${db:orders-db}:27017/data
        let mongo_uri = var("MONGO_URI").unwrap_or_else(|| {
            let host = var("MONGO_HOST")
                .or_else(|| var("DB"))
                .unwrap_or_else(|| "orders-db".to_string());
            let host = if host.contains(':') {
                host
            } else {
                format!("{host}:27017")
            };
            let database = var("MONGO_DATABASE").unwrap_or_else(|| "data".to_string());
            format!("mongodb://{host}/{database}")
        });

        // Java: http://payment{.domain}/paymentAuth and http://shipping{.domain}/shipping
        let domain = var("DOMAIN").map(|d| format!(".{d}")).unwrap_or_default();
        let payment_host = var("PAYMENT_HOST").unwrap_or_else(|| "payment".to_string());
        let shipping_host = var("SHIPPING_HOST").unwrap_or_else(|| "shipping".to_string());

        let proxy = match (var("PROXY_HOST"), var("PROXY_PORT")) {
            (Some(h), Some(p)) => Some(format!("http://{h}:{p}")),
            _ => None,
        };

        Config {
            port,
            mongo_uri,
            payment_url: format!("http://{payment_host}{domain}/paymentAuth"),
            shipping_url: format!("http://{shipping_host}{domain}/shipping"),
            http_timeout: seconds("HTTP_TIMEOUT", 5),
            mongo_timeout: seconds("MONGO_TIMEOUT", 10),
            proxy,
            service_name: var("SERVICE_NAME").unwrap_or_else(|| "orders".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(pairs: &[(&str, &str)]) -> Config {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults_match_java() {
        let c = cfg(&[]);
        assert_eq!(c.port, 80);
        assert_eq!(c.mongo_uri, "mongodb://orders-db:27017/data");
        assert_eq!(c.payment_url, "http://payment/paymentAuth");
        assert_eq!(c.shipping_url, "http://shipping/shipping");
        assert_eq!(c.http_timeout, Duration::from_secs(5));
        assert_eq!(c.service_name, "orders");
        assert!(c.proxy.is_none());
    }

    #[test]
    fn overrides() {
        let c = cfg(&[
            ("PORT", "8082"),
            ("MONGO_HOST", "mongo.local"),
            ("DOMAIN", "svc.cluster.local"),
            ("SHIPPING_HOST", "ship:8080"),
            ("HTTP_TIMEOUT", "1.5"),
            ("PROXY_HOST", "proxy"),
            ("PROXY_PORT", "3128"),
        ]);
        assert_eq!(c.port, 8082);
        assert_eq!(c.mongo_uri, "mongodb://mongo.local:27017/data");
        assert_eq!(c.payment_url, "http://payment.svc.cluster.local/paymentAuth");
        assert_eq!(c.shipping_url, "http://ship:8080.svc.cluster.local/shipping");
        assert_eq!(c.http_timeout, Duration::from_millis(1500));
        assert_eq!(c.proxy.as_deref(), Some("http://proxy:3128"));
        let c = cfg(&[("MONGO_URI", "mongodb://db:27018/other")]);
        assert_eq!(c.mongo_uri, "mongodb://db:27018/other");
    }
}
