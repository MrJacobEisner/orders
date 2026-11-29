//! HTTP calls to the user, carts, payment and shipping services.

use reqwest::header::ACCEPT;
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

pub const HAL_JSON: &str = "application/hal+json";
pub const APPLICATION_JSON: &str = "application/json";

#[derive(Debug)]
pub enum CallError {
    Timeout(String),
    Failed(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Timeout(m) => write!(f, "timeout: {m}"),
            CallError::Failed(m) => write!(f, "failed: {m}"),
        }
    }
}

fn classify(url: &str, e: reqwest::Error) -> CallError {
    if e.is_timeout() {
        CallError::Timeout(format!("{url}: {e}"))
    } else {
        CallError::Failed(format!("{url}: {e}"))
    }
}

pub struct Downstream {
    client: reqwest::Client,
    pub payment_url: String,
    pub shipping_url: String,
}

impl Downstream {
    /// `timeout` applies to every call, like Java's `http.timeout` (5s).
    pub fn new(
        payment_url: String,
        shipping_url: String,
        timeout: Duration,
        proxy: Option<&str>,
    ) -> Result<Self, reqwest::Error> {
        let mut builder = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(timeout)
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(64)
            .tcp_nodelay(true);
        builder = match proxy {
            Some(p) => builder.proxy(reqwest::Proxy::all(p)?),
            None => builder.no_proxy(),
        };
        Ok(Downstream {
            client: builder.build()?,
            payment_url,
            shipping_url,
        })
    }

    pub async fn get_json(&self, url: &str, accept: &str) -> Result<Value, CallError> {
        let resp = self
            .client
            .get(url)
            .header(ACCEPT, accept)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| classify(url, e))?;
        let bytes = resp.bytes().await.map_err(|e| classify(url, e))?;
        serde_json::from_slice(&bytes).map_err(|e| CallError::Failed(format!("{url}: invalid JSON: {e}")))
    }

    /// POSTs JSON; `None` when the response has no body.
    pub async fn post_json<B: Serialize + ?Sized>(&self, url: &str, body: &B) -> Result<Option<Value>, CallError> {
        let resp = self
            .client
            .post(url)
            .header(ACCEPT, APPLICATION_JSON)
            .json(body)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| classify(url, e))?;
        let bytes = resp.bytes().await.map_err(|e| classify(url, e))?;
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(None);
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| CallError::Failed(format!("{url}: invalid JSON: {e}")))
    }
}
