use std::env;
use std::time::Duration;

/// Runtime configuration, matching the Java Spring Boot properties.
#[derive(Clone, Debug)]
pub struct Config {
    pub port: u16,
    pub mongo_uri: String,
    pub domain: String,
    pub http_timeout: Duration,
    /// Public base URL used when minting HAL `_links` (e.g. `http://orders`).
    pub self_base: String,
    /// Test / ops override for payment endpoint (otherwise derived from `domain`).
    pub payment_override: Option<String>,
    /// Test / ops override for shipping endpoint (otherwise derived from `domain`).
    pub shipping_override: Option<String>,
}

impl Config {
    pub fn from_env() -> Self {
        // Tolerate JAVA_OPTS leftover from the Java container entrypoint.
        let _ = env::var("JAVA_OPTS");

        let port: u16 = env::var("port")
            .or_else(|_| env::var("PORT"))
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(8082);

        let db_host = env::var("db").unwrap_or_else(|_| "orders-db".to_string());
        let mongo_uri = env::var("MONGODB_URI")
            .or_else(|_| env::var("spring.data.mongodb.uri"))
            .unwrap_or_else(|_| format!("mongodb://{}:27017/data", db_host));

        let domain = env::var("domain").unwrap_or_default();

        let http_timeout_secs: u64 = env::var("http.timeout")
            .or_else(|_| env::var("HTTP_TIMEOUT"))
            .ok()
            .and_then(|t| t.parse().ok())
            .unwrap_or(5);

        let self_base = env::var("SELF_BASE_URL").unwrap_or_else(|_| {
            if domain.is_empty() {
                "http://orders".to_string()
            } else {
                format!("http://orders.{}", domain)
            }
        });

        let payment_override = env::var("PAYMENT_URI").ok().filter(|s| !s.is_empty());
        let shipping_override = env::var("SHIPPING_URI").ok().filter(|s| !s.is_empty());

        Config {
            port,
            mongo_uri,
            domain,
            http_timeout: Duration::from_secs(http_timeout_secs),
            self_base,
            payment_override,
            shipping_override,
        }
    }

    pub fn payment_uri(&self) -> String {
        self.payment_override.clone().unwrap_or_else(|| {
            format!("http://payment{}/paymentAuth", self.domain_suffix())
        })
    }

    pub fn shipping_uri(&self) -> String {
        self.shipping_override.clone().unwrap_or_else(|| {
            format!("http://shipping{}/shipping", self.domain_suffix())
        })
    }

    fn domain_suffix(&self) -> String {
        if self.domain.is_empty() {
            String::new()
        } else {
            format!(".{}", self.domain)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Config {
        Config {
            port: 80,
            mongo_uri: "mongodb://localhost:27017/data".into(),
            domain: String::new(),
            http_timeout: Duration::from_secs(5),
            self_base: "http://orders".into(),
            payment_override: None,
            shipping_override: None,
        }
    }

    #[test]
    fn payment_uri_without_domain() {
        let cfg = base();
        assert_eq!(cfg.payment_uri(), "http://payment/paymentAuth");
        assert_eq!(cfg.shipping_uri(), "http://shipping/shipping");
    }

    #[test]
    fn payment_uri_with_domain() {
        let mut cfg = base();
        cfg.domain = "sock-shop".into();
        cfg.self_base = "http://orders.sock-shop".into();
        assert_eq!(cfg.payment_uri(), "http://payment.sock-shop/paymentAuth");
        assert_eq!(cfg.shipping_uri(), "http://shipping.sock-shop/shipping");
    }

    #[test]
    fn payment_override_wins() {
        let mut cfg = base();
        cfg.payment_override = Some("http://127.0.0.1:9/paymentAuth".into());
        assert_eq!(cfg.payment_uri(), "http://127.0.0.1:9/paymentAuth");
    }
}
