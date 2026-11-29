//! Integration tests against a live MongoDB and wiremock payment/shipping/user stubs.
//!
//! Env: `MONGODB_URI` (default `mongodb://127.0.0.1:27018/data`)

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use orders::clients::UpstreamClients;
use orders::config::Config;
use orders::db::OrderStore;
use orders::models::*;
use orders::{app_router, AppState};
use serde_json::Value;
use std::time::Duration;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn mongo_uri() -> String {
    std::env::var("MONGODB_URI").unwrap_or_else(|_| "mongodb://127.0.0.1:27018/data".into())
}

fn test_config() -> Config {
    Config {
        port: 8082,
        mongo_uri: mongo_uri(),
        domain: String::new(),
        http_timeout: Duration::from_secs(5),
        self_base: "http://orders".into(),
        payment_override: None,
        shipping_override: None,
    }
}

async fn make_state(config: Config) -> AppState {
    let store = OrderStore::connect(&config.mongo_uri)
        .await
        .expect("mongo connect");
    let clients = UpstreamClients::new(config.http_timeout);
    AppState {
        store,
        clients,
        config,
    }
}

async fn seed_order(store: &OrderStore, id: &str, customer_id: &str) -> CustomerOrder {
    let order = CustomerOrder {
        id: Some(id.to_string()),
        customer_id: customer_id.to_string(),
        customer: Customer {
            id: Some(customer_id.to_string()),
            first_name: "Eve".into(),
            last_name: "Tester".into(),
            username: "eve".into(),
            addresses: vec![],
            cards: vec![],
        },
        address: Address {
            id: Some("a1".into()),
            number: "12".into(),
            street: "Sock Lane".into(),
            city: "London".into(),
            postcode: "E1".into(),
            country: "UK".into(),
        },
        card: Card {
            id: Some("c1".into()),
            long_num: "4111111111111111".into(),
            expires: "12/28".into(),
            ccv: "123".into(),
        },
        items: vec![Item {
            id: Some("i1".into()),
            item_id: "sock-1".into(),
            quantity: 2,
            unit_price: 10.0,
        }],
        shipment: Shipment {
            id: "ship-1".into(),
            name: customer_id.to_string(),
        },
        date: Utc::now(),
        total: 24.99,
    };
    store.save(&order).await.expect("seed save")
}

async fn json_body(res: axum::response::Response) -> Value {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

async fn mount_checkout_resources(mock: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/customers/c1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "c1",
            "firstName": "Eve",
            "lastName": "Tester",
            "username": "eve",
            "_links": { "self": { "href": format!("{}/customers/c1", mock.uri()) } }
        })))
        .mount(mock)
        .await;

    Mock::given(method("GET"))
        .and(path("/addresses/a1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "a1",
            "number": "1",
            "street": "Main",
            "city": "London",
            "postcode": "E1",
            "country": "UK"
        })))
        .mount(mock)
        .await;

    Mock::given(method("GET"))
        .and(path("/cards/card1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "card1",
            "longNum": "4111111111111111",
            "expires": "12/28",
            "ccv": "123"
        })))
        .mount(mock)
        .await;

    Mock::given(method("GET"))
        .and(path("/carts/c1/items"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            { "id": "i1", "itemId": "sock", "quantity": 1, "unitPrice": 10.0 }
        ])))
        .mount(mock)
        .await;
}

fn order_body(mock: &MockServer) -> Value {
    serde_json::json!({
        "customer": format!("{}/customers/c1", mock.uri()),
        "address": format!("{}/addresses/a1", mock.uri()),
        "card": format!("{}/cards/card1", mock.uri()),
        "items": format!("{}/carts/c1/items", mock.uri()),
    })
}

#[tokio::test]
async fn health_reports_orders_and_db() {
    let state = make_state(test_config()).await;
    let app = app_router(state);
    let res = app
        .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = json_body(res).await;
    assert!(body["health"].as_array().unwrap().len() >= 2);
    assert_eq!(body["health"][0]["service"], "orders");
    assert_eq!(body["health"][1]["service"], "orders-db");
    assert_eq!(body["health"][1]["status"], "OK");
}

#[tokio::test]
async fn list_and_get_seeded_orders_hal() {
    let state = make_state(test_config()).await;
    let id = format!("itest-{}", uuid::Uuid::new_v4());
    let cust = format!("cust-{}", uuid::Uuid::new_v4());
    seed_order(&state.store, &id, &cust).await;

    let app = app_router(state.clone());
    let res = app
        .oneshot(Request::builder().uri("/orders").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = json_body(res).await;
    assert!(body["_embedded"]["customerOrders"].is_array());
    assert!(body["_links"]["self"].is_object());
    assert!(body["_links"]["search"].is_object());
    assert!(body["page"]["totalElements"].as_u64().unwrap() >= 1);

    let app = app_router(state.clone());
    let res = app
        .oneshot(
            Request::builder()
                .uri(format!("/orders/{}", id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = json_body(res).await;
    assert_eq!(body["id"], id);
    assert_eq!(body["customerId"], cust);
    assert_eq!(
        body["_links"]["order"]["href"],
        format!("http://orders/orders/{}", id)
    );
    assert!((body["total"].as_f64().unwrap() - 24.99).abs() < 0.01);

    let app = app_router(state);
    let res = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/orders/search/customerId?custId={}&sort=date",
                    cust
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = json_body(res).await;
    let orders = body["_embedded"]["customerOrders"].as_array().unwrap();
    assert!(!orders.is_empty());
    assert!(orders.iter().any(|o| o["id"] == id));
}

#[tokio::test]
async fn create_order_happy_path_with_mocks() {
    let mock = MockServer::start().await;
    mount_checkout_resources(&mock).await;

    Mock::given(method("POST"))
        .and(path("/paymentAuth"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "authorised": true,
            "message": "Payment authorised"
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/shipping"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "ship-xyz",
            "name": "c1"
        })))
        .mount(&mock)
        .await;

    let mut config = test_config();
    config.payment_override = Some(format!("{}/paymentAuth", mock.uri()));
    config.shipping_override = Some(format!("{}/shipping", mock.uri()));
    let state = make_state(config).await;
    let app = app_router(state);

    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/orders")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&order_body(&mock)).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();

    let status = res.status();
    let body = json_body(res).await;
    assert_eq!(status, StatusCode::CREATED, "body={:?}", body);
    assert!(body["id"].as_str().unwrap().len() > 0);
    assert_eq!(body["customerId"], "c1");
    assert!((body["total"].as_f64().unwrap() - 14.99).abs() < 0.01);
    assert_eq!(body["shipment"]["name"], "c1");
    assert!(body["_links"]["self"]["href"].as_str().unwrap().contains("/orders/"));
}

#[tokio::test]
async fn create_order_rejects_missing_fields() {
    let state = make_state(test_config()).await;
    let app = app_router(state);
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/orders")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"customer":"http://x"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_ACCEPTABLE);
}

#[tokio::test]
async fn create_order_payment_declined_returns_406() {
    let mock = MockServer::start().await;
    mount_checkout_resources(&mock).await;

    Mock::given(method("POST"))
        .and(path("/paymentAuth"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "authorised": false,
            "message": "Payment declined: amount exceeds 105.00"
        })))
        .mount(&mock)
        .await;

    let mut config = test_config();
    config.payment_override = Some(format!("{}/paymentAuth", mock.uri()));
    config.shipping_override = Some(format!("{}/shipping", mock.uri()));
    let state = make_state(config).await;
    let app = app_router(state);

    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/orders")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&order_body(&mock)).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_ACCEPTABLE);
}

#[tokio::test]
async fn metrics_exposes_prometheus() {
    let state = make_state(test_config()).await;
    let app = app_router(state);
    let res = app
        .oneshot(Request::builder().uri("/metrics").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("orders_http_requests_total") || text.contains("#"));
}
