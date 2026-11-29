#![allow(dead_code)]
//! Shared test harness: mock user/carts/payment/shipping services and a
//! helper that runs the orders router on an ephemeral port.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use orders::downstream::Downstream;
use orders::store::Store;
use orders::{router, AppState};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const CUSTOMER_ID: &str = "57a98d98e4b00679b4a830b2";
pub const ADDRESS_ID: &str = "57a98d98e4b00679b4a830b0";
pub const CARD_ID: &str = "57a98d98e4b00679b4a830b1";

#[derive(Default)]
pub struct Mock {
    pub payments: Mutex<Vec<Value>>,
    pub shipments: Mutex<Vec<Value>>,
    pub empty_payment_body: std::sync::atomic::AtomicBool,
}

async fn customer(Path(id): Path<String>) -> Response {
    if id != CUSTOMER_ID {
        return (StatusCode::NOT_FOUND, Json(json!({"error": "not found", "status_code": 404}))).into_response();
    }
    let href = format!("http://user/customers/{id}");
    Json(json!({
        "firstName": "User", "lastName": "Name", "username": "user", "id": id,
        "_links": {
            "addresses": {"href": format!("{href}/addresses")},
            "cards": {"href": format!("{href}/cards")},
            "customer": {"href": href},
            "self": {"href": href}
        }
    }))
    .into_response()
}

async fn address(Path(id): Path<String>) -> Json<Value> {
    Json(json!({
        "street": "Whitelees Road", "number": "246", "country": "United Kingdom",
        "city": "Glasgow", "postcode": "G67 3DL", "id": id,
        "_links": {"self": {"href": format!("http://user/addresses/{id}")}}
    }))
}

async fn card(Path(id): Path<String>) -> Json<Value> {
    Json(json!({
        "longNum": "5544154011345918", "expires": "08/19", "ccv": "958", "id": id,
        "_links": {"self": {"href": format!("http://user/cards/{id}")}}
    }))
}

async fn items(Path(cart): Path<String>) -> Response {
    let item = |id: &str, item_id: &str, q: i32, p: f64| json!({"id": id, "itemId": item_id, "quantity": q, "unitPrice": p});
    match cart.as_str() {
        "small" => Json(json!([
            item("6b0b74af7e3e3c0007a5f399", "3395a43e-2d88-40de-b95f-e00e1502085b", 1, 18.0),
            item("6b0b74b07e3e3c0007a5f39a", "808a2de1-1aaa-4c25-a9b9-6612e8f29a38", 1, 17.32),
        ]))
        .into_response(),
        "big" => Json(json!([
            item("6b0b74597e3e3c0007a5f38d", "03fef6ac-1896-4ce8-bd69-b798f85c6e0b", 1, 99.99),
            item("6b0b74597e3e3c0007a5f38e", "3395a43e-2d88-40de-b95f-e00e1502085b", 1, 18.0),
        ]))
        .into_response(),
        "slow" => {
            tokio::time::sleep(Duration::from_secs(3)).await;
            Json(json!([])).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Behaves like the Go payment service with its default 100.00 limit.
async fn payment(State(mock): State<Arc<Mock>>, Json(body): Json<Value>) -> Response {
    mock.payments.lock().unwrap().push(body.clone());
    if mock.empty_payment_body.load(std::sync::atomic::Ordering::Relaxed) {
        return StatusCode::OK.into_response();
    }
    let amount = body["amount"].as_f64().unwrap_or(0.0);
    if amount > 100.0 {
        Json(json!({"authorised": false, "message": "Payment declined: amount exceeds 100.00"})).into_response()
    } else {
        Json(json!({"authorised": true, "message": "Payment authorised"})).into_response()
    }
}

async fn shipping(State(mock): State<Arc<Mock>>, Json(body): Json<Value>) -> Response {
    mock.shipments.lock().unwrap().push(body.clone());
    (StatusCode::CREATED, Json(body)).into_response()
}

pub async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

pub struct Harness {
    pub orders: String,
    pub downstream: String,
    pub mock: Arc<Mock>,
    pub state: AppState,
    pub http: reqwest::Client,
}

impl Harness {
    pub async fn start(store: Store, timeout: Duration) -> Self {
        let mock = Arc::new(Mock::default());
        let mock_app = Router::new()
            .route("/customers/{id}", get(customer))
            .route("/addresses/{id}", get(address))
            .route("/cards/{id}", get(card))
            .route("/carts/{id}/items", get(items))
            .route("/paymentAuth", post(payment))
            .route("/shipping", post(shipping))
            .with_state(mock.clone());
        let downstream_url = serve(mock_app).await;
        let downstream = Downstream::new(
            format!("{downstream_url}/paymentAuth"),
            format!("{downstream_url}/shipping"),
            timeout,
            None,
        )
        .unwrap();
        let state = AppState::new(store, downstream, "orders");
        let orders = serve(router(state.clone())).await;
        Harness { orders, downstream: downstream_url, mock, state, http: reqwest::Client::new() }
    }

    pub fn order_request(&self, cart: &str) -> Value {
        self.order_request_for(CUSTOMER_ID, cart)
    }

    pub fn order_request_for(&self, customer: &str, cart: &str) -> Value {
        let d = &self.downstream;
        json!({
            "customer": format!("{d}/customers/{customer}"),
            "address": format!("{d}/addresses/{ADDRESS_ID}"),
            "card": format!("{d}/cards/{CARD_ID}"),
            "items": format!("{d}/carts/{cart}/items"),
        })
    }

    pub async fn post_order(&self, body: &Value) -> (StatusCode, String, Option<String>) {
        let resp = self
            .http
            .post(format!("{}/orders", self.orders))
            .json(body)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let ct = resp.headers().get("content-type").map(|v| v.to_str().unwrap().to_string());
        (status, resp.text().await.unwrap(), ct)
    }

    /// GET with `Host: orders` so links match what the front-end sees.
    pub async fn get(&self, path: &str) -> (StatusCode, String) {
        let resp = self
            .http
            .get(format!("{}{path}", self.orders))
            .header("host", "orders")
            .send()
            .await
            .unwrap();
        let status = resp.status();
        (status, resp.text().await.unwrap())
    }
}
