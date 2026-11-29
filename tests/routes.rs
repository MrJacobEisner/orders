//! Route-level integration tests.
//!
//! Upstream services (user, carts, payment, shipping) are replaced by an
//! in-process mock HTTP server. Tests that need MongoDB run only when
//! `ORDERS_TEST_MONGO=host:port` points at a MongoDB >= 3.6 (e.g. mongo:4.4);
//! they use a unique database per test run and drop it afterwards.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    body::Body,
    extract::{Path, State},
    http::{Request, StatusCode},
    routing::{get, post},
    Json, Router,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use orders::{router, AppState, Config};

#[derive(Clone, Default)]
struct Mock {
    base: Arc<Mutex<String>>,
    last_payment: Arc<Mutex<Option<Value>>>,
    last_shipment: Arc<Mutex<Option<Value>>>,
}

async fn customer(State(m): State<Mock>, Path(id): Path<String>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if id == "slow" {
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    if id == "missing" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let base = m.base.lock().unwrap().clone();
    Json(json!({
        "firstName": "User", "lastName": "Name", "username": "user", "id": id,
        "_links": {"self": {"href": format!("{base}/customers/{id}")}}
    }))
    .into_response()
}

async fn address(Path(id): Path<String>) -> Json<Value> {
    Json(
        json!({"street": "Whitelees Road", "number": "246", "country": "United Kingdom",
        "city": "Glasgow", "postcode": "G67 3DL", "id": id,
        "_links": {"self": {"href": format!("http://user/addresses/{id}")}}}),
    )
}

async fn card(Path(id): Path<String>) -> Json<Value> {
    Json(
        json!({"longNum": "5544154011345918", "expires": "08/19", "ccv": "958", "id": id,
        "_links": {"self": {"href": format!("http://user/cards/{id}")}}}),
    )
}

async fn items(Path(id): Path<String>) -> Json<Value> {
    match id.as_str() {
        "expensive" => Json(json!([
            {"id": "6b0b80cb3a871a0007c32f26", "itemId": "03fef6ac-1896-4ce8-bd69-b798f85c6e0b", "quantity": 1, "unitPrice": 99.99},
            {"id": "6b0b80cc3a871a0007c32f27", "itemId": "3395a43e-2d88-40de-b95f-e00e1502085b", "quantity": 1, "unitPrice": 18.0}
        ])),
        _ => Json(json!([
            {"id": "6b0b80cc3a871a0007c32f27", "itemId": "3395a43e-2d88-40de-b95f-e00e1502085b", "quantity": 1, "unitPrice": 18.0},
            {"id": "6b0b80d33a871a0007c32f28", "itemId": "510a0d7e-8e83-4193-b483-e27e09ddc34d", "quantity": 2, "unitPrice": 15.0}
        ])),
    }
}

async fn payment(State(m): State<Mock>, Json(body): Json<Value>) -> Json<Value> {
    let amount = body["amount"].as_f64().unwrap_or(0.0);
    *m.last_payment.lock().unwrap() = Some(body);
    if amount > 105.0 {
        Json(json!({"authorised": false, "message": "Payment declined: amount exceeds 105.00"}))
    } else {
        Json(json!({"authorised": true, "message": "Payment authorised"}))
    }
}

async fn shipping(State(m): State<Mock>, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    *m.last_shipment.lock().unwrap() = Some(body.clone());
    (StatusCode::CREATED, Json(body))
}

async fn start_mock() -> (String, Mock) {
    let mock = Mock::default();
    let app = Router::new()
        .route("/customers/{id}", get(customer))
        .route("/addresses/{id}", get(address))
        .route("/cards/{id}", get(card))
        .route("/carts/{id}/items", get(items))
        .route("/paymentAuth", post(payment))
        .route("/shipping", post(shipping))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    *mock.base.lock().unwrap() = base.clone();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, mock)
}

fn mongo_target() -> Option<(String, String)> {
    let v = std::env::var("ORDERS_TEST_MONGO").ok()?;
    let (h, p) = v.split_once(':').unwrap_or((v.as_str(), "27017"));
    Some((h.to_string(), p.to_string()))
}

fn state(base: &str, mongo: Option<(String, String)>, db_name: &str) -> AppState {
    let (host, port) = mongo.unwrap_or(("127.0.0.1".into(), "1".into()));
    let args = vec![
        format!("--db={host}"),
        format!("--db.port={port}"),
        format!("--db.name={db_name}"),
        "--db.timeout=1".to_string(),
        "--http.timeout=1".to_string(),
        format!("--payment.url={base}/paymentAuth"),
        format!("--shipping.url={base}/shipping"),
    ];
    AppState::new(Config::from_sources(args, |_| None)).unwrap()
}

struct Resp {
    status: StatusCode,
    content_type: String,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

async fn call(app: &Router, method: &str, uri: &str, body: Option<(&str, String)>) -> Resp {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "orders");
    let req = match body {
        Some((ct, s)) => b.header("content-type", ct).body(Body::from(s)).unwrap(),
        None => {
            b = b.header("accept", "*/*");
            b.body(Body::empty()).unwrap()
        }
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let content_type = resp
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    Resp {
        status,
        content_type,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

fn order_body(base: &str, cust: &str, cart: &str) -> String {
    json!({
        "customer": format!("{base}/customers/{cust}"),
        "address": format!("{base}/addresses/57a98d98e4b00679b4a830b0"),
        "card": format!("{base}/cards/57a98d98e4b00679b4a830b1"),
        "items": format!("{base}/carts/{cart}/items"),
    })
    .to_string()
}

// ------------------------------------------------------- no database needed

#[tokio::test]
async fn post_requires_all_links() {
    let (base, _) = start_mock().await;
    let app = router(state(&base, None, "unused"));
    for body in ["{}", r#"{"customer":"http://user/customers/1"}"#] {
        let r = call(
            &app,
            "POST",
            "/orders",
            Some(("application/json", body.into())),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE);
        assert_eq!(r.content_type, "application/hal+json;charset=UTF-8");
        let v = r.json();
        assert_eq!(v["status"], 406);
        assert_eq!(v["error"], "Not Acceptable");
        assert_eq!(
            v["exception"],
            "works.weave.socks.orders.controllers.OrdersController$InvalidOrderException"
        );
        assert_eq!(
            v["message"],
            "Invalid order request. Order requires customer, address, card and items."
        );
        assert_eq!(v["path"], "/orders");
    }
}

#[tokio::test]
async fn post_rejects_unreadable_bodies() {
    let (base, _) = start_mock().await;
    let app = router(state(&base, None, "unused"));
    let r = call(
        &app,
        "POST",
        "/orders",
        Some(("application/json", "notjson".into())),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        r.json()["exception"],
        "org.springframework.http.converter.HttpMessageNotReadableException"
    );
    let r = call(&app, "POST", "/orders", Some(("text/plain", "{}".into()))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["cause"], Value::Null);
    let r = call(
        &app,
        "POST",
        "/orders",
        Some((
            "application/json",
            r#"{"customer":"not a url","address":"a","card":"b","items":"c"}"#.into(),
        )),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn payment_declined_is_406_with_message() {
    let (base, mock) = start_mock().await;
    let app = router(state(&base, None, "unused"));
    let r = call(
        &app,
        "POST",
        "/orders",
        Some((
            "application/json",
            order_body(&base, "57a98d98e4b00679b4a830b2", "expensive"),
        )),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE);
    let v = r.json();
    assert_eq!(v["message"], "Payment declined: amount exceeds 105.00");
    assert_eq!(
        v["exception"],
        "works.weave.socks.orders.controllers.OrdersController$PaymentDeclinedException"
    );
    // Payment request has the Java PaymentRequest shape.
    let p = mock.last_payment.lock().unwrap().clone().unwrap();
    let keys: Vec<_> = p.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["address", "card", "customer", "amount"]);
    assert_eq!(p["address"]["id"], Value::Null);
    assert_eq!(p["customer"]["addresses"], json!([]));
    assert_eq!(p["card"]["longNum"], "5544154011345918");
    assert!((p["amount"].as_f64().unwrap() - 122.98).abs() < 0.001);
}

#[tokio::test]
async fn upstream_errors_and_timeouts_are_500() {
    let (base, _) = start_mock().await;
    let app = router(state(&base, None, "unused"));
    let r = call(
        &app,
        "POST",
        "/orders",
        Some(("application/json", order_body(&base, "missing", "cheap"))),
    )
    .await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        r.json()["message"],
        "Unable to create order due to unspecified IO error."
    );
    assert_eq!(r.json()["exception"], "java.lang.IllegalStateException");

    let r = call(
        &app,
        "POST",
        "/orders",
        Some(("application/json", order_body(&base, "slow", "cheap"))),
    )
    .await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        r.json()["message"],
        "Unable to create order due to timeout from one of the services."
    );
}

#[tokio::test]
async fn static_hal_documents() {
    let (base, _) = start_mock().await;
    let app = router(state(&base, None, "unused"));
    let r = call(&app, "GET", "/", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.content_type, "application/hal+json;charset=UTF-8");
    assert_eq!(
        r.json()["_links"]["customerOrders"]["href"],
        "http://orders/orders{?page,size,sort}"
    );
    assert!(r.body.starts_with("{\n  \"_links\" : {"));
    let r = call(&app, "GET", "/orders/search", None).await;
    assert_eq!(
        r.json()["_links"]["findByCustomerId"]["href"],
        "http://orders/orders/search/customerId{?custId}"
    );
    let r = call(&app, "GET", "/profile/orders", None).await;
    assert_eq!(r.content_type, "application/alps+json;charset=UTF-8");
    assert_eq!(
        r.json()["alps"]["descriptors"][0]["id"],
        "order-representation"
    );
    let r = call(&app, "GET", "/profile", None).await;
    assert_eq!(
        r.json()["_links"]["customerOrders"]["href"],
        "http://orders/profile/orders"
    );
}

#[tokio::test]
async fn unknown_route_and_method() {
    let (base, _) = start_mock().await;
    let app = router(state(&base, None, "unused"));
    let r = call(&app, "GET", "/foo", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json()["message"], "No message available");
    assert_eq!(r.json()["path"], "/foo");
    let r = call(
        &app,
        "PUT",
        "/orders",
        Some(("application/json", "{}".into())),
    )
    .await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn health_reports_db_error_and_metrics_record_requests() {
    let (base, _) = start_mock().await;
    let app = router(state(&base, None, "unused"));
    let r = call(&app, "GET", "/health", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.content_type, "application/json;charset=UTF-8");
    let v = r.json();
    assert_eq!(v["health"][0]["service"], "orders");
    assert_eq!(v["health"][0]["status"], "OK");
    assert_eq!(v["health"][1]["service"], "orders-db");
    assert_eq!(v["health"][1]["status"], "err");
    assert!(v["health"][0]["date"].as_str().unwrap().ends_with('Z'));

    let r = call(&app, "GET", "/metrics", None).await;
    assert_eq!(r.content_type, "text/plain; version=0.0.4;charset=utf-8");
    assert!(r.body.contains(
        r#"http_request_duration_seconds_count{method="GET",path="/health",service="orders",status_code="200"} 1"#
    ));
}

// ------------------------------------------------------ MongoDB-backed tests

#[tokio::test]
async fn full_order_lifecycle_with_mongo() {
    let Some(mongo) = mongo_target() else {
        eprintln!("skipped: set ORDERS_TEST_MONGO=host:port to run");
        return;
    };
    let (base, mock) = start_mock().await;
    let db_name = format!("orders_test_{}", std::process::id());
    let st = state(&base, Some(mongo), &db_name);
    let db = st.db.clone();
    let app = router(st);
    let cust = "57a98d98e4b00679b4a830b2";

    // create
    let r = call(
        &app,
        "POST",
        "/orders",
        Some(("application/json", order_body(&base, cust, "cheap"))),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert_eq!(r.content_type, "application/hal+json;charset=UTF-8");
    assert!(r.body.contains("\"total\" : 52.989998"));
    let created = r.json();
    let keys: Vec<_> = created.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "id",
            "customerId",
            "customer",
            "address",
            "card",
            "items",
            "shipment",
            "date",
            "total"
        ]
    );
    assert_eq!(created["customerId"], cust);
    assert_eq!(created["customer"]["id"], Value::Null);
    assert_eq!(created["items"][1]["quantity"], 2);
    let ship = mock.last_shipment.lock().unwrap().clone().unwrap();
    assert_eq!(ship["name"], cust);
    assert_eq!(created["shipment"]["id"], ship["id"]);
    let id = created["id"].as_str().unwrap().to_string();

    // document layout in MongoDB
    use mongodb::bson::{doc, oid::ObjectId, Bson, Document};
    let raw: Document = db
        .collection::<Document>("customerOrder")
        .find_one(doc! {"_id": ObjectId::parse_str(&id).unwrap()})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        raw.get_str("_class").unwrap(),
        "works.weave.socks.orders.entities.CustomerOrder"
    );
    assert!(matches!(raw.get("date"), Some(Bson::DateTime(_))));
    assert!(matches!(raw.get("total"), Some(Bson::Double(_))));
    let item = raw.get_array("items").unwrap()[0].as_document().unwrap();
    assert!(matches!(item.get("_id"), Some(Bson::ObjectId(_))));

    // second order, then read paths
    let r = call(
        &app,
        "POST",
        "/orders",
        Some(("application/json", order_body(&base, cust, "cheap"))),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);

    let r = call(&app, "GET", &format!("/orders/{id}"), None).await;
    assert_eq!(r.status, StatusCode::OK);
    let v = r.json();
    assert!(v.get("id").is_none());
    assert_eq!(
        v["_links"]["self"]["href"],
        format!("http://orders/orders/{id}")
    );

    let r = call(&app, "GET", "/orders?size=1&sort=date,desc", None).await;
    let v = r.json();
    assert_eq!(
        v["page"],
        json!({"size": 1, "totalElements": 2, "totalPages": 2, "number": 0})
    );
    assert_eq!(
        v["_links"]["next"]["href"],
        "http://orders/orders?page=1&size=1&sort=date,desc"
    );
    assert!(v["_links"].get("prev").is_none());
    assert_eq!(
        v["_embedded"]["customerOrders"].as_array().unwrap().len(),
        1
    );

    let r = call(
        &app,
        "GET",
        &format!("/orders/search/customerId?custId={cust}&sort=date"),
        None,
    )
    .await;
    let v = r.json();
    assert_eq!(
        v["_embedded"]["customerOrders"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        v["_links"]["self"]["href"],
        format!("http://orders/orders/search/customerId?custId={cust}&sort=date")
    );
    assert!(v.get("page").is_none());

    let r = call(&app, "GET", "/orders/search/customerId?custId=nobody", None).await;
    assert_eq!(r.json()["_embedded"]["customerOrders"], json!([]));

    let r = call(&app, "GET", "/orders/000000000000000000000000", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.body.is_empty());

    let r = call(&app, "DELETE", &format!("/orders/{id}"), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = call(&app, "DELETE", &format!("/orders/{id}"), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let r = call(&app, "GET", "/health", None).await;
    assert_eq!(r.json()["health"][1]["status"], "OK");

    db.drop().await.unwrap();
}
