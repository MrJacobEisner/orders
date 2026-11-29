//! End-to-end tests of the HTTP API against mock user/carts/payment/shipping services.

use axum::body::Body;
use axum::extract::Path;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_body_util::BodyExt;
use orders::app::{router, AppState};
use orders::config::Config;
use orders::services::Downstream;
use orders::store::MemoryStore;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

const CUSTOMER_ID: &str = "57a98d98e4b00679b4a830af";

/// Starts mock user, carts, payment and shipping services on one ephemeral port.
async fn mock_services(payment_limit: f64) -> String {
    let base = Arc::new(std::sync::OnceLock::<String>::new());
    let b = base.clone();
    let app = Router::new()
        .route(
            "/customers/:id",
            get(move |Path(id): Path<String>| {
                let b = b.clone();
                async move {
                    Json(json!({
                        "firstName": "User", "lastName": "Name", "username": "user", "id": id,
                        "_links": {"self": {"href": format!("{}/customers/{id}", b.get().unwrap())}}
                    }))
                }
            }),
        )
        .route(
            "/addresses/:id",
            get(|| async {
                Json(json!({"id": "a1", "number": "246", "street": "Whitelees Road", "city": "Glasgow",
                    "postcode": "G67 3DL", "country": "United Kingdom",
                    "_links": {"self": {"href": "http://user/addresses/a1"}}}))
            }),
        )
        .route(
            "/cards/:id",
            get(|| async {
                Json(json!({"id": "c1", "longNum": "5953580604169678", "expires": "08/19", "ccv": "678",
                    "_links": {"self": {"href": "http://user/cards/c1"}}}))
            }),
        )
        .route(
            "/carts/:id/items",
            get(|| async {
                Json(json!([
                    {"id": "6b0b731d8c42240007cfb1c9", "itemId": "a0a4f044-b040-410d-8ead-4de0446aec7e", "quantity": 2, "unitPrice": 12.0},
                    {"id": "6b0b731d8c42240007cfb1ca", "itemId": "808a2de1-1aaa-4c25-a9b9-6612e8f29a38", "quantity": 1, "unitPrice": 9.0}
                ]))
            }),
        )
        .route("/carts/slow/items", get(|| async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            Json(json!([]))
        }))
        .route(
            "/paymentAuth",
            post(move |Json(req): Json<Value>| async move {
                let amount = req["amount"].as_f64().unwrap_or(0.0);
                assert!(req["customer"]["firstName"].is_string());
                assert!(req["address"]["street"].is_string());
                assert!(req["card"]["longNum"].is_string());
                if amount > payment_limit {
                    Json(json!({"authorised": false, "message": "Payment declined: amount exceeds 100.00"}))
                } else {
                    Json(json!({"authorised": true, "message": "Payment authorised"}))
                }
            }),
        )
        .route(
            "/shipping",
            post(|Json(req): Json<Value>| async move {
                assert!(req["id"].as_str().map(|s| s.len() == 36).unwrap_or(false));
                (StatusCode::CREATED, Json(json!({"id": req["id"], "name": req["name"]})))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    base.set(url.clone()).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

struct Harness {
    app: Router,
    store: Arc<MemoryStore>,
    mocks: String,
}

async fn harness(payment_limit: f64) -> Harness {
    let mocks = mock_services(payment_limit).await;
    let mut config = Config::from_sources(Vec::<String>::new(), Vec::<(String, String)>::new());
    config.port = 80;
    let store = Arc::new(MemoryStore::default());
    let downstream = Downstream::new(
        Duration::from_secs(1),
        None,
        format!("{mocks}/paymentAuth"),
        format!("{mocks}/shipping"),
    );
    let app = router(AppState::new(&config, store.clone(), downstream));
    Harness { app, store, mocks }
}

struct Reply {
    status: StatusCode,
    content_type: Option<String>,
    context: Option<String>,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

impl Harness {
    async fn call(&self, method: &str, uri: &str, content_type: Option<&str>, body: &str) -> Reply {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "orders");
        if let Some(ct) = content_type {
            req = req.header("content-type", ct);
        }
        let res = self
            .app
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let header = |n: &str| {
            res.headers()
                .get(n)
                .map(|v| v.to_str().unwrap().to_string())
        };
        let (status, content_type, context) = (
            res.status(),
            header("content-type"),
            header("x-application-context"),
        );
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        Reply {
            status,
            content_type,
            context,
            body: String::from_utf8(bytes.to_vec()).unwrap(),
        }
    }

    async fn get(&self, uri: &str) -> Reply {
        self.call("GET", uri, None, "").await
    }

    async fn place(&self, cart: &str) -> Reply {
        let body = json!({
            "customer": format!("{}/customers/{CUSTOMER_ID}", self.mocks),
            "address": format!("{}/addresses/a1", self.mocks),
            "card": format!("{}/cards/c1", self.mocks),
            "items": format!("{}/carts/{cart}/items", self.mocks),
        });
        self.call(
            "POST",
            "/orders",
            Some("application/json"),
            &body.to_string(),
        )
        .await
    }
}

#[tokio::test]
async fn places_order_and_exposes_it_through_hal_resources() {
    let h = harness(100.0).await;
    let created = h.place(CUSTOMER_ID).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    assert_eq!(
        created.content_type.as_deref(),
        Some("application/hal+json;charset=UTF-8")
    );
    assert_eq!(created.context.as_deref(), Some("orders:80"));
    assert!(
        created.body.starts_with("{\n  \"id\" : \""),
        "Jackson pretty layout: {}",
        created.body
    );
    let order = created.json();
    assert_eq!(order["customerId"], CUSTOMER_ID);
    assert_eq!(order["customer"]["id"], Value::Null);
    assert_eq!(order["customer"]["firstName"], "User");
    assert_eq!(order["address"]["street"], "Whitelees Road");
    assert_eq!(order["items"].as_array().unwrap().len(), 2);
    assert_eq!(order["shipment"]["name"], CUSTOMER_ID);
    assert_eq!(created.body.matches("\"total\" : 37.989998").count(), 1);
    let id = order["id"].as_str().unwrap().to_string();
    assert_eq!(h.store.all().len(), 1);

    let list = h.get("/orders").await;
    assert_eq!(list.status, StatusCode::OK);
    let list = list.json();
    let embedded = &list["_embedded"]["customerOrders"][0];
    assert!(embedded.get("id").is_none());
    assert_eq!(
        embedded["_links"]["self"]["href"],
        format!("http://orders/orders/{id}")
    );
    assert_eq!(
        embedded["_links"]["order"]["href"],
        format!("http://orders/orders/{id}")
    );
    assert_eq!(
        list["page"],
        json!({"size": 20, "totalElements": 1, "totalPages": 1, "number": 0})
    );
    assert_eq!(
        list["_links"]["search"]["href"],
        "http://orders/orders/search"
    );

    let one = h.get(&format!("/orders/{id}")).await;
    assert_eq!(one.status, StatusCode::OK);
    assert!(one.json()["date"].as_str().unwrap().ends_with("+0000"));

    let found = h
        .get(&format!(
            "/orders/search/customerId?custId={CUSTOMER_ID}&sort=date"
        ))
        .await
        .json();
    assert_eq!(
        found["_embedded"]["customerOrders"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        found["_links"]["self"]["href"],
        format!("http://orders/orders/search/customerId?custId={CUSTOMER_ID}&sort=date")
    );

    assert_eq!(
        h.call("DELETE", &format!("/orders/{id}"), None, "")
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        h.get(&format!("/orders/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn rejects_incomplete_orders_with_406() {
    let h = harness(100.0).await;
    let res = h
        .call(
            "POST",
            "/orders",
            Some("application/json"),
            r#"{"customer":"http://user/customers/1"}"#,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_ACCEPTABLE);
    let body = res.json();
    assert_eq!(
        body["message"],
        "Invalid order request. Order requires customer, address, card and items."
    );
    assert_eq!(
        body["exception"],
        "works.weave.socks.orders.controllers.OrdersController$InvalidOrderException"
    );
    assert_eq!(body["path"], "/orders");
    assert!(h.store.all().is_empty());
}

#[tokio::test]
async fn declined_payment_returns_406_and_stores_nothing() {
    let h = harness(10.0).await;
    let res = h.place(CUSTOMER_ID).await;
    assert_eq!(res.status, StatusCode::NOT_ACCEPTABLE);
    assert_eq!(
        res.json()["message"],
        "Payment declined: amount exceeds 100.00"
    );
    assert!(h.store.all().is_empty());
}

#[tokio::test]
async fn downstream_failures_map_to_java_errors() {
    let h = harness(100.0).await;
    let timeout = h.place("slow").await;
    assert_eq!(timeout.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        timeout.json()["message"],
        "Unable to create order due to timeout from one of the services."
    );

    let body = json!({"customer": "http://127.0.0.1:1/customers/1", "address": "http://127.0.0.1:1/a",
        "card": "http://127.0.0.1:1/c", "items": "http://127.0.0.1:1/i"});
    let io = h
        .call(
            "POST",
            "/orders",
            Some("application/json"),
            &body.to_string(),
        )
        .await;
    assert_eq!(io.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        io.json()["message"],
        "Unable to create order due to unspecified IO error."
    );

    let ct = h.call("POST", "/orders", Some("text/plain"), "{}").await;
    assert_eq!(ct.status, StatusCode::BAD_REQUEST);
    let bad = h
        .call("POST", "/orders", Some("application/json"), "{nope")
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn repository_metadata_endpoints() {
    let h = harness(100.0).await;
    let root = h.get("/").await;
    assert_eq!(
        root.content_type.as_deref(),
        Some("application/hal+json;charset=UTF-8")
    );
    assert_eq!(
        root.json(),
        json!({"_links": {"customerOrders": {"href": "http://orders/orders{?page,size,sort}", "templated": true},
            "profile": {"href": "http://orders/profile"}}})
    );
    let search = h.get("/orders/search").await.json();
    assert_eq!(
        search["_links"]["findByCustomerId"]["href"],
        "http://orders/orders/search/customerId{?custId}"
    );
    let profile = h.get("/profile/orders").await;
    assert_eq!(
        profile.json()["alps"]["descriptors"][0]["href"],
        "http://orders/profile/orders"
    );
    assert_eq!(
        h.get("/orders/search/nothing").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.get("/orders/abc/items").await.status,
        StatusCode::NOT_FOUND
    );
    let missing = h.get("/foo").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["message"], "No message available");
}

#[tokio::test]
async fn health_reports_database_state_and_metrics_record_routes() {
    let h = harness(100.0).await;
    let ok = h.get("/health").await;
    assert_eq!(
        ok.content_type.as_deref(),
        Some("application/json;charset=UTF-8")
    );
    let ok = ok.json();
    assert_eq!(ok["health"][0]["service"], "orders");
    assert_eq!(
        ok["health"][1],
        json!({"service": "orders-db", "status": "OK", "date": ok["health"][1]["date"]})
    );

    h.store.unavailable.store(true, Ordering::Relaxed);
    let down = h.get("/health").await;
    assert_eq!(down.status, StatusCode::OK);
    assert_eq!(down.json()["health"][1]["status"], "err");
    assert_eq!(
        h.get("/orders").await.status,
        StatusCode::INTERNAL_SERVER_ERROR
    );

    let metrics = h.get("/metrics").await.body;
    assert!(metrics.contains("# TYPE request_duration_seconds histogram"));
    assert!(metrics.contains(
        r#"request_duration_seconds_count{method="GET",route="/health",service="orders",status_code="200"} 2"#
    ));
    assert!(metrics.contains(r#"route="/orders",service="orders",status_code="500""#));
}

#[tokio::test]
async fn head_and_options_follow_spring_data_rest() {
    let h = harness(100.0).await;
    let id = h.place(CUSTOMER_ID).await.json()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let send = |method: &str, uri: &str| {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "orders")
            .body(Body::empty())
            .unwrap();
        h.app.clone().oneshot(req)
    };
    let header = |res: &axum::response::Response, name: &str| {
        res.headers()
            .get_all(name)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("|")
    };

    let res = send("HEAD", "/orders?page=1&size=2").await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        header(&res, "link"),
        "<http://orders/orders?page=1&size=2>;rel=\"self\",<http://orders/profile/orders>;rel=\"profile\",<http://orders/orders/search>;rel=\"search\""
    );
    let res = send("HEAD", &format!("/orders/{id}")).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        header(&res, "link"),
        format!(
            "<http://orders/orders/{id}>;rel=\"self\",<http://orders/orders/{id}>;rel=\"order\""
        )
    );
    let res = send("HEAD", "/orders/000000000000000000000000")
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        send("HEAD", "/").await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let res = send("HEAD", "/health").await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        header(&res, "content-type"),
        "application/json;charset=UTF-8"
    );

    let res = send("OPTIONS", "/orders").await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(header(&res, "allow"), "GET,POST,HEAD,OPTIONS");
    let res = send("OPTIONS", &format!("/orders/{id}")).await.unwrap();
    assert_eq!(header(&res, "allow"), "DELETE,GET,HEAD,PUT,OPTIONS,PATCH");
    assert_eq!(
        header(&res, "accept-patch"),
        "application/merge-patch+json|application/json-patch+json|application/json"
    );
    let res = send("OPTIONS", "/").await.unwrap();
    assert_eq!(header(&res, "allow"), "GET,HEAD");
    let res = send("OPTIONS", "/profile/orders").await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_ACCEPTABLE);
}
