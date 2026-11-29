//! Runtime configuration, accepting the same knobs as the Spring Boot service:
//! `--port=80`, `--db=orders-db`, `--domain=`, `--http.timeout=5`, `--proxy.host`/`--proxy.port`
//! as command-line flags or environment variables (e.g. `port`, `PORT`, `db`, `DB`).

use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub port: u16,
    pub mongo_uri: String,
    pub domain: String,
    pub http_timeout: Duration,
    pub proxy: Option<String>,
    pub application_name: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self::from_sources(std::env::args().skip(1), std::env::vars())
    }

    pub fn from_sources(
        args: impl IntoIterator<Item = String>,
        env: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        let mut props: HashMap<String, String> = HashMap::new();
        for (k, v) in env {
            props.insert(normalise(&k), v);
        }
        for arg in args {
            if let Some((k, v)) = arg.strip_prefix("--").and_then(|a| a.split_once('=')) {
                props.insert(normalise(k), v.to_string());
            }
        }
        let get = |k: &str| props.get(k).filter(|v| !v.is_empty()).cloned();

        let port = get("server_port")
            .or_else(|| get("port"))
            .and_then(|p| p.parse().ok())
            .unwrap_or(8082);
        let mongo_uri = get("spring_data_mongodb_uri").unwrap_or_else(|| {
            format!(
                "mongodb://{}:27017/data",
                get("db").unwrap_or_else(|| "orders-db".into())
            )
        });
        let http_timeout = get("http_timeout")
            .and_then(|t| t.parse().ok())
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(5));
        let proxy = get("proxy_host").map(|host| {
            let port = get("proxy_port").unwrap_or_else(|| "80".into());
            format!("http://{host}:{port}")
        });
        Config {
            port,
            mongo_uri,
            domain: get("domain").unwrap_or_default(),
            http_timeout,
            proxy,
            application_name: get("spring_application_name").unwrap_or_else(|| "orders".into()),
        }
    }

    fn service_uri(&self, host: &str, path: &str) -> String {
        if self.domain.is_empty() {
            format!("http://{host}{path}")
        } else {
            format!("http://{host}.{}{path}", self.domain)
        }
    }

    pub fn payment_uri(&self) -> String {
        self.service_uri("payment", "/paymentAuth")
    }

    pub fn shipping_uri(&self) -> String {
        self.service_uri("shipping", "/shipping")
    }
}

/// Spring relaxed binding: `server.port`, `SERVER_PORT` and `server-port` are the same key.
fn normalise(key: &str) -> String {
    key.to_ascii_lowercase().replace(['.', '-'], "_")
}

/// The URI with any `user:password@` userinfo masked, for logging.
pub fn redact_credentials(uri: &str) -> String {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return uri.to_string();
    };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{scheme}://***@{}", &rest[at + 1..]),
        None => uri.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(args: &[&str], env: &[(&str, &str)]) -> Config {
        Config::from_sources(
            args.iter().map(|s| s.to_string()),
            env.iter().map(|(k, v)| (k.to_string(), v.to_string())),
        )
    }

    #[test]
    fn defaults_match_spring_application_properties() {
        let c = cfg(&[], &[]);
        assert_eq!(c.port, 8082);
        assert_eq!(c.mongo_uri, "mongodb://orders-db:27017/data");
        assert_eq!(c.payment_uri(), "http://payment/paymentAuth");
        assert_eq!(c.shipping_uri(), "http://shipping/shipping");
        assert_eq!(c.http_timeout, Duration::from_secs(5));
        assert_eq!(c.proxy, None);
    }

    #[test]
    fn honours_flags_and_env() {
        let c = cfg(
            &["--port=80", "--domain=svc.local", "--proxy.host=squid"],
            &[("DB", "mongo"), ("HTTP_TIMEOUT", "9"), ("port", "1234")],
        );
        assert_eq!(c.port, 80);
        assert_eq!(c.mongo_uri, "mongodb://mongo:27017/data");
        assert_eq!(c.payment_uri(), "http://payment.svc.local/paymentAuth");
        assert_eq!(c.http_timeout, Duration::from_secs(9));
        assert_eq!(c.proxy.as_deref(), Some("http://squid:80"));
    }

    #[test]
    fn redacts_mongo_credentials() {
        assert_eq!(
            redact_credentials("mongodb://admin:s3cret@orders-db:27017/data"),
            "mongodb://***@orders-db:27017/data"
        );
        assert_eq!(
            redact_credentials("mongodb://orders-db:27017/data"),
            "mongodb://orders-db:27017/data"
        );
    }
}
