use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;

use crate::models::{Address, Card, Customer, Item, PaymentRequest, PaymentResponse, Shipment};

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("HTTP request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("upstream returned {status}: {body}")]
    Upstream { status: u16, body: String },
    #[error("failed to parse upstream response: {0}")]
    Parse(String),
}

#[derive(Clone)]
pub struct UpstreamClients {
    pub http: Client,
}

impl UpstreamClients {
    pub fn new(timeout: std::time::Duration) -> Self {
        let http = Client::builder()
            .timeout(timeout)
            .build()
            .expect("reqwest client");
        Self { http }
    }

    /// Fetch a HAL resource and extract the content object (ignores `_links`).
    pub async fn get_hal_entity<T: DeserializeOwned>(&self, url: &str) -> Result<T, ClientError> {
        let resp = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT, "application/hal+json, application/json")
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(ClientError::Upstream {
                status: status.as_u16(),
                body,
            });
        }
        let value: Value = serde_json::from_str(&body)
            .map_err(|e| ClientError::Parse(format!("{}: {}", e, body)))?;
        // Strip HAL `_links` / `_embedded` so entity deserialization is clean.
        let mut entity = value;
        if let Some(obj) = entity.as_object_mut() {
            obj.remove("_links");
            obj.remove("_embedded");
        }
        serde_json::from_value(entity).map_err(|e| ClientError::Parse(e.to_string()))
    }

    pub async fn get_address(&self, url: &str) -> Result<Address, ClientError> {
        self.get_hal_entity(url).await
    }

    pub async fn get_customer(&self, url: &str) -> Result<Customer, ClientError> {
        self.get_hal_entity(url).await
    }

    pub async fn get_card(&self, url: &str) -> Result<Card, ClientError> {
        self.get_hal_entity(url).await
    }

    /// Cart items endpoint returns a plain JSON array.
    pub async fn get_items(&self, url: &str) -> Result<Vec<Item>, ClientError> {
        let resp = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(ClientError::Upstream {
                status: status.as_u16(),
                body,
            });
        }
        serde_json::from_str(&body).map_err(|e| ClientError::Parse(format!("{}: {}", e, body)))
    }

    pub async fn post_payment(
        &self,
        uri: &str,
        req: &PaymentRequest,
    ) -> Result<PaymentResponse, ClientError> {
        self.post_json(uri, req).await
    }

    pub async fn post_shipping(&self, uri: &str, shipment: &Shipment) -> Result<Shipment, ClientError> {
        self.post_json(uri, shipment).await
    }

    async fn post_json<B: Serialize, R: DeserializeOwned>(
        &self,
        uri: &str,
        body: &B,
    ) -> Result<R, ClientError> {
        let resp = self
            .http
            .post(uri)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "application/json")
            .json(body)
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(ClientError::Upstream {
                status: status.as_u16(),
                body: text,
            });
        }
        serde_json::from_str(&text).map_err(|e| ClientError::Parse(format!("{}: {}", e, text)))
    }
}

/// Parse the trailing path segment from a HAL self href (customer id).
pub fn parse_id_from_href(href: &str) -> Option<String> {
    let re = regex::Regex::new(r"[\w-]+$").ok()?;
    re.find(href).map(|m| m.as_str().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_customer_id() {
        assert_eq!(
            parse_id_from_href("http://user/customers/57a98d98e4b00679b4a830b2"),
            Some("57a98d98e4b00679b4a830b2".into())
        );
        assert_eq!(
            parse_id_from_href("http://user/customers/cust-1"),
            Some("cust-1".into())
        );
    }
}
