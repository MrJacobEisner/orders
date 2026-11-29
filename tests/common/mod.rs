#![allow(dead_code)]

use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use orders::{AppState, Config, Store, app};
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header as hdr, method, path},
};

pub const CUSTOMER_ID: &str = "57a98d98e4b00679b4a830b2";

pub struct Upstreams {
    pub server: MockServer,
}

impl Upstreams {
    pub async fn start() -> Self {
        Upstreams {
            server: MockServer::start().await,
        }
    }

    pub fn uri(&self, p: &str) -> String {
        format!("{}{}", self.server.uri(), p)
    }

    /// Mount user and carts responses shaped like the real services.
    pub async fn mount_user_and_carts(&self, items: Value) {
        let base = self.server.uri();
        Mock::given(method("GET"))
            .and(path(format!("/customers/{CUSTOMER_ID}")))
            .and(hdr("accept", "application/hal+json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "firstName": "User", "lastName": "Name", "username": "user",
                "id": CUSTOMER_ID,
                "_links": {
                    "addresses": {"href": format!("{base}/customers/{CUSTOMER_ID}/addresses")},
                    "cards": {"href": format!("{base}/customers/{CUSTOMER_ID}/cards")},
                    "customer": {"href": format!("{base}/customers/{CUSTOMER_ID}")},
                    "self": {"href": format!("{base}/customers/{CUSTOMER_ID}")}
                }
            })))
            .mount(&self.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/addresses/a1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "street": "Whitelees Road", "number": "246", "country": "United Kingdom",
                "city": "Glasgow", "postcode": "G67 3DL", "id": "a1",
                "_links": {"self": {"href": format!("{base}/addresses/a1")}}
            })))
            .mount(&self.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/cards/c1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "longNum": "5544154011345918", "expires": "08/19", "ccv": "958", "id": "c1",
                "_links": {"self": {"href": format!("{base}/cards/c1")}}
            })))
            .mount(&self.server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/carts/{CUSTOMER_ID}/items")))
            .and(hdr("accept", "application/json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(items))
            .mount(&self.server)
            .await;
    }

    pub async fn mount_payment(&self, resp: ResponseTemplate) {
        Mock::given(method("POST"))
            .and(path("/paymentAuth"))
            .respond_with(resp)
            .mount(&self.server)
            .await;
    }

    pub async fn mount_shipping(&self) {
        Mock::given(method("POST"))
            .and(path("/shipping"))
            .respond_with(|req: &wiremock::Request| {
                // The Java shipping service echoes the shipment back with 201.
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                ResponseTemplate::new(201).set_body_json(body)
            })
            .mount(&self.server)
            .await;
    }

    pub fn order_request(&self) -> Value {
        json!({
            "customer": self.uri(&format!("/customers/{CUSTOMER_ID}")),
            "address": self.uri("/addresses/a1"),
            "card": self.uri("/cards/c1"),
            "items": self.uri(&format!("/carts/{CUSTOMER_ID}/items")),
        })
    }

    pub fn config(&self, timeout: Duration) -> Config {
        let mut c = Config::from_lookup(|_| None);
        c.payment_url = self.uri("/paymentAuth");
        c.shipping_url = self.uri("/shipping");
        c.http_timeout = timeout;
        c
    }
}

pub fn authorised() -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({"authorised": true, "message": "Payment authorised"}))
}

pub fn test_app(config: Config, store: Store) -> Router {
    app(AppState::new(config, store).unwrap())
}

pub struct Resp {
    pub status: StatusCode,
    pub content_type: Option<String>,
    pub text: String,
}

impl Resp {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text)
            .unwrap_or_else(|e| panic!("invalid JSON ({e}): {:?}", self.text))
    }
}

pub async fn call(app: &Router, req: Request<Body>) -> Resp {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    Resp {
        status,
        content_type,
        text: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

pub async fn get(app: &Router, uri: &str) -> Resp {
    call(
        app,
        Request::get(uri)
            .header("host", "orders")
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

pub async fn post_json(app: &Router, uri: &str, body: &Value) -> Resp {
    call(
        app,
        Request::post(uri)
            .header("host", "orders")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}
