//! HTTP calls to the user, carts, payment and shipping services.

use crate::model::{Address, Card, Customer, Item, Shipment};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug)]
pub enum CallError {
    Timeout,
    Io(String),
}

impl From<reqwest::Error> for CallError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            CallError::Timeout
        } else {
            CallError::Io(e.to_string())
        }
    }
}

const HAL_JSON: &str = "application/hal+json";

/// A HAL resource: its content plus the `self` link that identifies it.
pub struct Resource<T> {
    pub content: T,
    pub self_href: Option<String>,
}

#[derive(Serialize)]
pub struct PaymentRequest {
    pub address: Value,
    pub card: Value,
    pub customer: Value,
    pub amount: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PaymentResponse {
    pub authorised: bool,
    pub message: Option<String>,
}

#[derive(Clone)]
pub struct Downstream {
    client: reqwest::Client,
    pub payment_uri: String,
    pub shipping_uri: String,
}

impl Downstream {
    pub fn new(
        timeout: Duration,
        proxy: Option<&str>,
        payment_uri: String,
        shipping_uri: String,
    ) -> Self {
        let mut builder = reqwest::Client::builder()
            .timeout(timeout)
            .pool_idle_timeout(Duration::from_secs(30))
            .no_proxy();
        if let Some(proxy) = proxy {
            if let Ok(p) = reqwest::Proxy::all(proxy) {
                builder = builder.proxy(p);
            }
        }
        Downstream {
            client: builder.build().expect("valid HTTP client configuration"),
            payment_uri,
            shipping_uri,
        }
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        uri: &str,
        accept: &str,
    ) -> Result<(T, Value), CallError> {
        let response = self
            .client
            .get(uri)
            .header(reqwest::header::ACCEPT, accept)
            .send()
            .await?
            .error_for_status()?;
        let body: Value = response.json().await?;
        let content =
            serde_json::from_value(body.clone()).map_err(|e| CallError::Io(e.to_string()))?;
        Ok((content, body))
    }

    async fn get_resource<T: DeserializeOwned>(&self, uri: &str) -> Result<Resource<T>, CallError> {
        let (content, body) = self.get_json(uri, HAL_JSON).await?;
        let self_href = body
            .pointer("/_links/self/href")
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok(Resource { content, self_href })
    }

    pub async fn customer(&self, uri: &str) -> Result<Resource<Customer>, CallError> {
        self.get_resource(uri).await
    }

    // As with Spring HATEOAS `Resource<T>`, a top-level resource's `id` is not bound to the
    // content (it is claimed by the resource itself); embedded ids are kept.
    pub async fn address(&self, uri: &str) -> Result<Resource<Address>, CallError> {
        let mut resource: Resource<Address> = self.get_resource(uri).await?;
        resource.content.id = None;
        Ok(resource)
    }

    pub async fn card(&self, uri: &str) -> Result<Resource<Card>, CallError> {
        let mut resource: Resource<Card> = self.get_resource(uri).await?;
        resource.content.id = None;
        Ok(resource)
    }

    pub async fn items(&self, uri: &str) -> Result<Vec<Item>, CallError> {
        let (items, _): (Option<Vec<Item>>, _) = self.get_json(uri, "application/json").await?;
        Ok(items.unwrap_or_default())
    }

    async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        uri: &str,
        body: &B,
    ) -> Result<Option<T>, CallError> {
        let response = self
            .client
            .post(uri)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(body)
            .send()
            .await?
            .error_for_status()?;
        let bytes = response.bytes().await?;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| CallError::Io(e.to_string()))
    }

    pub async fn authorise(
        &self,
        request: &PaymentRequest,
    ) -> Result<Option<PaymentResponse>, CallError> {
        self.post(&self.payment_uri, request).await
    }

    pub async fn ship(&self, shipment: &Shipment) -> Result<Option<Shipment>, CallError> {
        self.post(&self.shipping_uri, shipment).await
    }
}

/// Java's `parseId`: the trailing `[\w-]+` of the customer's self link.
pub fn parse_id(href: &str) -> Option<String> {
    let tail: String = href
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if tail.is_empty() {
        None
    } else {
        Some(tail.chars().rev().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_customer_id_from_self_link() {
        assert_eq!(
            parse_id("http://user/customers/57a98d98e4b00679b4a830af").as_deref(),
            Some("57a98d98e4b00679b4a830af")
        );
        assert_eq!(
            parse_id("http://user/customers/abc-1_2").as_deref(),
            Some("abc-1_2")
        );
        assert_eq!(parse_id("http://user/customers/"), None);
    }
}
