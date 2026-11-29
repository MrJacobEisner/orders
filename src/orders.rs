//! `POST /orders` business logic, a port of `OrdersController.newOrder`.
//!
//! Flow (identical to the Java service):
//! 1. fetch customer, address, card (HAL, from `user`) and items (JSON array,
//!    from `carts`) concurrently;
//! 2. wait for each result in the order items, address, card, customer, each
//!    wait bounded by `HTTP_TIMEOUT` (default 5 s);
//! 3. total = sum(quantity * unitPrice) + 4.99 (Java `float` arithmetic);
//! 4. `POST` the payment request; `authorised: false` -> 406;
//! 5. `POST` a shipment `{id: <uuid>, name: <customerId>}` to shipping;
//! 6. save and return the order (201).

use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use regex::Regex;
use reqwest::{Client, Url, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::task::JoinHandle;

use crate::{
    error::ApiError,
    model::{Address, Card, Customer, CustomerOrder, Item, Shipment, calculate_total},
    store::Store,
    views::{AddressView, CardView, CustomerView},
};

/// Request body of `POST /orders` (`NewOrderResource`): links to the resources to order.
#[derive(Debug, Default, Deserialize)]
pub struct NewOrder {
    pub customer: Option<String>,
    pub address: Option<String>,
    pub card: Option<String>,
    pub items: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Href {
    href: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Links {
    #[serde(rename = "self")]
    self_: Option<Href>,
}

/// HAL customer resource as served by the `user` service.
#[derive(Debug, Deserialize)]
struct CustomerResource {
    #[serde(flatten)]
    customer: Customer,
    #[serde(rename = "_links")]
    links: Option<Links>,
}

/// Item as served by `carts` (keeps its `id`, unlike the HAL resources).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CartItem {
    id: Option<String>,
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    quantity: Option<i32>,
    #[serde(default)]
    unit_price: Option<f32>,
}

impl From<CartItem> for Item {
    fn from(c: CartItem) -> Self {
        let d = Item::default();
        Item {
            id: c.id,
            item_id: c.item_id.or(d.item_id),
            quantity: c.quantity.unwrap_or(d.quantity),
            unit_price: c.unit_price.unwrap_or(d.unit_price),
        }
    }
}

#[derive(Serialize)]
struct PaymentRequest<'a> {
    address: AddressView<'a>,
    card: CardView<'a>,
    customer: CustomerView<'a>,
    amount: f32,
}

#[derive(Debug, Deserialize)]
struct PaymentResponse {
    #[serde(default)]
    authorised: bool,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Serialize)]
struct ShipmentRequest<'a> {
    id: &'a str,
    name: &'a str,
}

#[derive(Debug, Deserialize)]
struct ShipmentResponse {
    id: Option<String>,
    name: Option<String>,
}

const HAL_ACCEPT: &str = "application/hal+json";
const JSON_ACCEPT: &str = "application/json";

/// A spawned task that is aborted if the order fails before it is awaited.
struct Task<T>(JoinHandle<T>);

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<T> Future for Task<T> {
    type Output = Result<T, tokio::task::JoinError>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

type Fetch<T> = Result<T, String>;

fn spawn<T: Send + 'static>(f: impl Future<Output = Fetch<T>> + Send + 'static) -> Task<Fetch<T>> {
    Task(tokio::spawn(f))
}

/// `future.get(timeout, SECONDS)`.
async fn wait<T>(task: &mut Task<Fetch<T>>, timeout: Duration) -> Result<T, ApiError> {
    match tokio::time::timeout(timeout, task).await {
        Err(_) => Err(ApiError::timeout()),
        Ok(Err(join)) => Err(ApiError::io(join)),
        Ok(Ok(Err(e))) => Err(ApiError::io(e)),
        Ok(Ok(Ok(v))) => Ok(v),
    }
}

async fn read_body(resp: reqwest::Response) -> Fetch<Vec<u8>> {
    let status = resp.status();
    let url = resp.url().to_string();
    let body = resp
        .bytes()
        .await
        .map_err(|e| format!("reading {url}: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "{url} returned {status}: {}",
            String::from_utf8_lossy(&body)
        ));
    }
    Ok(body.to_vec())
}

async fn get_json<T: DeserializeOwned>(client: Client, url: Url, accept: &'static str) -> Fetch<T> {
    tracing::debug!(%url, "requesting");
    let resp = client
        .get(url.clone())
        .header(header::ACCEPT, accept)
        .send()
        .await
        .map_err(|e| format!("GET {url}: {e}"))?;
    let body = read_body(resp).await?;
    serde_json::from_slice(&body).map_err(|e| format!("GET {url}: invalid body: {e}"))
}

/// POST JSON; `Ok(None)` when the response body is empty (Java gets `null`).
async fn post_json<B: Serialize, T: DeserializeOwned>(
    client: &Client,
    url: &str,
    body: &B,
) -> Fetch<Option<T>> {
    tracing::debug!(%url, "posting");
    let resp = client
        .post(url)
        .header(header::ACCEPT, JSON_ACCEPT)
        .json(body)
        .send()
        .await
        .map_err(|e| format!("POST {url}: {e}"))?;
    let body = read_body(resp).await?;
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| format!("POST {url}: invalid body: {e}"))
}

fn parse_url(s: &str) -> Result<Url, ApiError> {
    Url::parse(s).map_err(|e| ApiError::io(format!("invalid URL {s:?}: {e}")))
}

/// `OrdersController.parseId`: trailing `[\w-]+` of the customer's self link.
pub fn parse_id(href: &str) -> Option<String> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"[\w-]+$").expect("valid regex"));
    re.find(href).map(|m| m.as_str().to_string())
}

pub struct OrderService<'a> {
    pub client: &'a Client,
    pub store: &'a Store,
    pub payment_url: &'a str,
    pub shipping_url: &'a str,
    pub timeout: Duration,
}

impl OrderService<'_> {
    pub async fn create(&self, req: NewOrder) -> Result<CustomerOrder, ApiError> {
        let (Some(customer), Some(address), Some(card), Some(items)) =
            (req.customer, req.address, req.card, req.items)
        else {
            return Err(ApiError::invalid_order());
        };
        let (customer_url, address_url, card_url, items_url) = (
            parse_url(&customer)?,
            parse_url(&address)?,
            parse_url(&card)?,
            parse_url(&items)?,
        );

        let c = self.client.clone();
        let mut address_task = spawn(get_json::<Address>(c.clone(), address_url, HAL_ACCEPT));
        let mut customer_task = spawn(get_json::<CustomerResource>(
            c.clone(),
            customer_url,
            HAL_ACCEPT,
        ));
        let mut card_task = spawn(get_json::<Card>(c.clone(), card_url, HAL_ACCEPT));
        let mut items_task = spawn(get_json::<Vec<CartItem>>(c, items_url, JSON_ACCEPT));

        let t = self.timeout;
        let items: Vec<Item> = wait(&mut items_task, t)
            .await?
            .into_iter()
            .map(Item::from)
            .collect();
        let amount = calculate_total(&items);

        let address = wait(&mut address_task, t).await?;
        let card = wait(&mut card_task, t).await?;
        let customer = wait(&mut customer_task, t).await?;

        // Payment
        let payment = PaymentRequest {
            address: AddressView::new(&address, true),
            card: CardView::new(&card, true),
            customer: CustomerView::new(&customer.customer, true),
            amount,
        };
        tracing::info!(%amount, customer = ?customer.customer.username, "sending payment request");
        let payment: Option<PaymentResponse> =
            match tokio::time::timeout(t, post_json(self.client, self.payment_url, &payment)).await
            {
                Err(_) => return Err(ApiError::timeout()),
                Ok(Err(e)) => return Err(ApiError::io(e)),
                Ok(Ok(p)) => p,
            };
        tracing::info!(?payment, "received payment response");
        let payment = payment.ok_or_else(|| {
            ApiError::payment_declined(Some("Unable to parse authorisation packet".into()))
        })?;
        if !payment.authorised {
            return Err(ApiError::payment_declined(payment.message));
        }

        // Ship
        let href = customer
            .links
            .as_ref()
            .and_then(|l| l.self_.as_ref())
            .and_then(|s| s.href.as_deref())
            .unwrap_or_default();
        let customer_id = parse_id(href).ok_or_else(|| {
            ApiError::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                crate::error::ILLEGAL_STATE,
                format!("Could not parse user ID from: {href}"),
            )
        })?;
        let shipment_id = uuid::Uuid::new_v4().to_string();
        let shipment_req = ShipmentRequest {
            id: &shipment_id,
            name: &customer_id,
        };
        let shipment: Option<ShipmentResponse> =
            match tokio::time::timeout(t, post_json(self.client, self.shipping_url, &shipment_req))
                .await
            {
                Err(_) => return Err(ApiError::timeout()),
                Ok(Err(e)) => return Err(ApiError::io(e)),
                Ok(Ok(s)) => s,
            };

        let order = CustomerOrder {
            customer_id: Some(customer_id),
            customer: Some(customer.customer),
            address: Some(address),
            card: Some(card),
            items: Some(items),
            shipment: shipment.map(|s| Shipment {
                id: s.id,
                name: s.name,
            }),
            date: Some(mongodb::bson::DateTime::now()),
            total: amount,
            ..CustomerOrder::new()
        };

        let saved = self.store.insert(order).await.map_err(|e| {
            ApiError::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "org.springframework.dao.DataAccessResourceFailureException",
                e.to_string(),
            )
        })?;
        tracing::info!(id = ?saved.id, total = saved.total, "order created");
        Ok(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_id_like_java() {
        assert_eq!(
            parse_id("http://user/customers/57a98d98e4b00679b4a830b2").as_deref(),
            Some("57a98d98e4b00679b4a830b2")
        );
        assert_eq!(parse_id("http://x/a/b-c_d").as_deref(), Some("b-c_d"));
        assert_eq!(parse_id("http://x/a/"), None);
        assert_eq!(parse_id(""), None);
    }

    #[test]
    fn customer_resource_drops_ids_like_java() {
        let json = r#"{"firstName":"Probe","lastName":"One","username":"p","id":"6b0b72ffee11cb00011ace38",
            "_links":{"self":{"href":"http://user/customers/6b0b72ffee11cb00011ace38"}}}"#;
        let c: CustomerResource = serde_json::from_str(json).unwrap();
        assert_eq!(c.customer.id, None);
        assert_eq!(c.customer.first_name.as_deref(), Some("Probe"));
        assert!(c.customer.addresses.is_empty());
        assert_eq!(
            c.links.unwrap().self_.unwrap().href.as_deref(),
            Some("http://user/customers/6b0b72ffee11cb00011ace38")
        );
        let a: Address = serde_json::from_str(
            r#"{"street":"Main St","number":"12","country":"UK","city":"London","postcode":"N1","id":"x","_links":{}}"#,
        )
        .unwrap();
        assert_eq!(a.id, None);
        assert_eq!(a.street.as_deref(), Some("Main St"));
    }

    #[test]
    fn cart_items_keep_ids_and_java_defaults() {
        let items: Vec<CartItem> = serde_json::from_str(
            r#"[{"id":"6b0b730911f7c60007ca78ba","itemId":"a","quantity":2,"unitPrice":18.0},{}]"#,
        )
        .unwrap();
        let items: Vec<Item> = items.into_iter().map(Item::from).collect();
        assert_eq!(items[0].id.as_deref(), Some("6b0b730911f7c60007ca78ba"));
        assert_eq!(items[0].quantity, 2);
        assert_eq!(items[1], Item::default());
    }
}
