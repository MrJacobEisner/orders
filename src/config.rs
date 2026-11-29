//! Runtime configuration.
//!
//! Mirrors the Spring Boot properties of the Java service. Every option can be
//! given as a Java-style `--name=value` argument (highest precedence) or as an
//! environment variable; otherwise the Java defaults apply.
//!
//! | argument           | env var          | default      |
//! |--------------------|------------------|--------------|
//! | `--port`           | `PORT`           | `80`         |
//! | `--db`             | `DB`             | `orders-db`  |
//! | `--db.port`        | `DB_PORT`        | `27017`      |
//! | `--db.name`        | `DB_NAME`        | `data`       |
//! | `--domain`         | `DOMAIN`         | (empty)      |
//! | `--http.timeout`   | `HTTP_TIMEOUT`   | `5` seconds  |
//! | `--proxy.host`     | `PROXY_HOST`     | (none)       |
//! | `--proxy.port`     | `PROXY_PORT`     | (none)       |
//! | `--payment.url`    | `PAYMENT_URL`    | `http://payment[.domain]/paymentAuth` |
//! | `--shipping.url`   | `SHIPPING_URL`   | `http://shipping[.domain]/shipping`   |

use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    pub port: u16,
    pub db_host: String,
    pub db_port: u16,
    pub db_name: String,
    pub domain: String,
    pub http_timeout: Duration,
    pub db_timeout: Duration,
    pub proxy: Option<(String, u16)>,
    pub payment_url: String,
    pub shipping_url: String,
}

impl Default for Config {
    fn default() -> Self {
        Config::from_sources(Vec::<String>::new(), |_| None)
    }
}

impl Config {
    /// Build the configuration from process arguments and environment.
    pub fn from_process() -> Config {
        Config::from_sources(std::env::args().skip(1), |k| std::env::var(k).ok())
    }

    pub fn from_sources<I, F>(args: I, env: F) -> Config
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
        F: Fn(&str) -> Option<String>,
    {
        let mut a: HashMap<String, String> = HashMap::new();
        for arg in args {
            let arg = arg.as_ref();
            if let Some(rest) = arg.strip_prefix("--") {
                if let Some((k, v)) = rest.split_once('=') {
                    a.insert(k.to_string(), v.to_string());
                }
            }
        }
        let get = |arg: &str, var: &str| -> Option<String> {
            a.get(arg)
                .cloned()
                .or_else(|| env(var))
                .filter(|v| !v.trim().is_empty())
        };

        let port = get("port", "PORT")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(80);
        let db_host = get("db", "DB").unwrap_or_else(|| "orders-db".into());
        let db_port = get("db.port", "DB_PORT")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(27017);
        let db_name = get("db.name", "DB_NAME").unwrap_or_else(|| "data".into());
        let domain = get("domain", "DOMAIN").unwrap_or_default();
        let http_timeout = get("http.timeout", "HTTP_TIMEOUT")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| *v > 0.0)
            .map(Duration::from_secs_f64)
            .unwrap_or(Duration::from_secs(5));
        let db_timeout = get("db.timeout", "DB_TIMEOUT")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| *v > 0.0)
            .map(Duration::from_secs_f64)
            .unwrap_or(Duration::from_secs(10));
        let proxy = match (
            get("proxy.host", "PROXY_HOST"),
            get("proxy.port", "PROXY_PORT"),
        ) {
            (Some(h), Some(p)) => p.trim().parse().ok().map(|p| (h, p)),
            _ => None,
        };
        let suffix = if domain.is_empty() {
            String::new()
        } else {
            format!(".{domain}")
        };
        let payment_url = get("payment.url", "PAYMENT_URL")
            .unwrap_or_else(|| format!("http://payment{suffix}/paymentAuth"));
        let shipping_url = get("shipping.url", "SHIPPING_URL")
            .unwrap_or_else(|| format!("http://shipping{suffix}/shipping"));

        Config {
            port,
            db_host,
            db_port,
            db_name,
            domain,
            http_timeout,
            db_timeout,
            proxy,
            payment_url,
            shipping_url,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_java() {
        let c = Config::default();
        assert_eq!(c.port, 80);
        assert_eq!(c.db_host, "orders-db");
        assert_eq!(c.db_port, 27017);
        assert_eq!(c.db_name, "data");
        assert_eq!(c.http_timeout, Duration::from_secs(5));
        assert_eq!(c.payment_url, "http://payment/paymentAuth");
        assert_eq!(c.shipping_url, "http://shipping/shipping");
        assert!(c.proxy.is_none());
    }

    #[test]
    fn args_override_env() {
        let env = |k: &str| match k {
            "PORT" => Some("9000".to_string()),
            "DB" => Some("envdb".to_string()),
            "DOMAIN" => Some("svc.local".to_string()),
            _ => None,
        };
        let c = Config::from_sources(["--port=8082", "--http.timeout=2"], env);
        assert_eq!(c.port, 8082);
        assert_eq!(c.db_host, "envdb");
        assert_eq!(c.http_timeout, Duration::from_secs(2));
        assert_eq!(c.payment_url, "http://payment.svc.local/paymentAuth");
        assert_eq!(c.shipping_url, "http://shipping.svc.local/shipping");
    }
}
