//! HTTP contract tests: upstream services mocked with wiremock, in-memory store.

mod common;

use std::time::Duration;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use common::*;
use orders::Store;
use serde_json::{Value, json};
use wiremock::ResponseTemplate;

const T: Duration = Duration::from_secs(5);

fn items() -> Value {
    json!([
        {"id": "6b0b730911f7c60007ca78ba", "itemId": "3395a43e-2d88-40de-b95f-e00e1502085b", "quantity": 2, "unitPrice": 18.0}
    ])
}

async fn happy_setup() -> (Upstreams, axum::Router, Store) {
    let up = Upstreams::start().await;
    up.mount_user_and_carts(items()).await;
    up.mount_payment(authorised()).await;
    up.mount_shipping().await;
    let store = Store::memory();
    let app = test_app(up.config(T), store.clone());
    (up, app, store)
}

#[tokio::test]
async fn create_order_end_to_end() {
    let (up, app, _store) = happy_setup().await;

    let r = post_json(&app, "/orders", &up.order_request()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(
        r.content_type.as_deref(),
        Some("application/hal+json;charset=UTF-8")
    );
    // Jackson pretty-printing like Spring Data REST.
    assert!(r.text.starts_with("{\n  \"id\" : \""), "{}", r.text);
    let body = r.json();
    let id = body["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 24);
    assert_eq!(body["customerId"], CUSTOMER_ID);
    assert_eq!(
        body["customer"],
        json!({"id": null, "firstName": "User", "lastName": "Name", "username": "user", "addresses": [], "cards": []})
    );
    assert_eq!(
        body["address"],
        json!({"id": null, "number": "246", "street": "Whitelees Road", "city": "Glasgow", "postcode": "G67 3DL", "country": "United Kingdom"})
    );
    assert_eq!(
        body["card"],
        json!({"id": null, "longNum": "5544154011345918", "expires": "08/19", "ccv": "958"})
    );
    assert_eq!(body["items"], items());
    assert_eq!(body["shipment"]["name"], CUSTOMER_ID);
    assert_eq!(body["shipment"]["id"].as_str().unwrap().len(), 36);
    assert!(r.text.contains("\"total\" : 40.989998"), "{}", r.text);
    let date = body["date"].as_str().unwrap();
    assert!(date.ends_with("+0000") && date.len() == 28, "{date}");
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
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

    // Upstream requests made like the Java service.
    let reqs = up.server.received_requests().await.unwrap();
    let payment = reqs
        .iter()
        .find(|r| r.url.path() == "/paymentAuth")
        .unwrap();
    let pbody: Value = serde_json::from_slice(&payment.body).unwrap();
    assert_eq!(
        payment.headers.get("content-type").unwrap(),
        "application/json"
    );
    assert_eq!(pbody["address"]["street"], "Whitelees Road");
    assert_eq!(pbody["card"]["longNum"], "5544154011345918");
    assert_eq!(pbody["customer"]["username"], "user");
    assert!(pbody["customer"]["id"].is_null());
    assert!((pbody["amount"].as_f64().unwrap() - 40.989998).abs() < 1e-6);
    let shipping = reqs.iter().find(|r| r.url.path() == "/shipping").unwrap();
    let sbody: Value = serde_json::from_slice(&shipping.body).unwrap();
    assert_eq!(sbody["name"], CUSTOMER_ID);
    assert_eq!(sbody["id"], body["shipment"]["id"]);

    // GET /orders/{id}: Spring Data REST item resource (ids hidden, _links added).
    let r = get(&app, &format!("/orders/{id}")).await;
    assert_eq!(r.status, StatusCode::OK);
    let one = r.json();
    assert!(one.get("id").is_none());
    assert!(one["customer"].get("id").is_none());
    assert!(one["items"][0].get("id").is_none());
    assert!(one["shipment"].get("id").is_none());
    assert_eq!(one["shipment"], json!({"name": CUSTOMER_ID}));
    assert_eq!(
        one["_links"],
        json!({"self": {"href": format!("http://orders/orders/{id}")}, "order": {"href": format!("http://orders/orders/{id}")}})
    );
    assert_eq!(one["date"], body["date"]);

    // Front-end query.
    let r = get(
        &app,
        &format!("/orders/search/customerId?sort=date&custId={CUSTOMER_ID}"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let s = r.json();
    let list = s["_embedded"]["customerOrders"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0], one);
    assert_eq!(
        s["_links"]["self"]["href"],
        format!("http://orders/orders/search/customerId?sort=date&custId={CUSTOMER_ID}")
    );
    assert!(s.get("page").is_none());

    // Unknown customer -> empty embedded list (not 404).
    let r = get(&app, "/orders/search/customerId?custId=nobody&sort=date").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["_embedded"]["customerOrders"], json!([]));
    assert!(r.text.contains("\"customerOrders\" : [ ]"));
}

#[tokio::test]
async fn search_sorts_by_date() {
    let (up, app, _store) = happy_setup().await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        let r = post_json(&app, "/orders", &up.order_request()).await;
        assert_eq!(r.status, StatusCode::CREATED);
        ids.push(r.json()["id"].as_str().unwrap().to_string());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let hrefs = |v: Value| -> Vec<String> {
        v["_embedded"]["customerOrders"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| {
                o["_links"]["self"]["href"]
                    .as_str()
                    .unwrap()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect()
    };
    let asc = hrefs(
        get(
            &app,
            &format!("/orders/search/customerId?custId={CUSTOMER_ID}&sort=date"),
        )
        .await
        .json(),
    );
    assert_eq!(asc, ids);
    let desc = hrefs(
        get(
            &app,
            &format!("/orders/search/customerId?custId={CUSTOMER_ID}&sort=date,desc"),
        )
        .await
        .json(),
    );
    let mut rev = ids.clone();
    rev.reverse();
    assert_eq!(desc, rev);
}

#[tokio::test]
async fn list_orders_paging_links() {
    let (up, app, _store) = happy_setup().await;

    let r = get(&app, "/orders").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.json(),
        json!({
            "_embedded": {"customerOrders": []},
            "_links": {
                "self": {"href": "http://orders/orders"},
                "profile": {"href": "http://orders/profile/orders"},
                "search": {"href": "http://orders/orders/search"}
            },
            "page": {"size": 20, "totalElements": 0, "totalPages": 0, "number": 0}
        })
    );

    for _ in 0..5 {
        assert_eq!(
            post_json(&app, "/orders", &up.order_request()).await.status,
            StatusCode::CREATED
        );
    }
    let v = get(&app, "/orders?page=1&size=2&sort=date,desc")
        .await
        .json();
    assert_eq!(
        v["_embedded"]["customerOrders"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        v["_links"],
        json!({
            "first": {"href": "http://orders/orders?page=0&size=2&sort=date,desc"},
            "prev": {"href": "http://orders/orders?page=0&size=2&sort=date,desc"},
            "self": {"href": "http://orders/orders"},
            "next": {"href": "http://orders/orders?page=2&size=2&sort=date,desc"},
            "last": {"href": "http://orders/orders?page=2&size=2&sort=date,desc"},
            "profile": {"href": "http://orders/profile/orders"},
            "search": {"href": "http://orders/orders/search"}
        })
    );
    assert_eq!(
        v["page"],
        json!({"size": 2, "totalElements": 5, "totalPages": 3, "number": 1})
    );

    // Invalid paging parameters fall back to defaults like Spring.
    let v = get(&app, "/orders?page=-1&size=0").await.json();
    assert_eq!(v["page"]["size"], 20);
    assert_eq!(v["page"]["number"], 0);
    assert_eq!(v["_links"].get("first"), None);
    let v = get(&app, "/orders?size=5000").await.json();
    assert_eq!(v["page"]["size"], 1000);

    // Root and search resources.
    let v = get(&app, "/").await.json();
    assert_eq!(
        v["_links"]["customerOrders"],
        json!({"href": "http://orders/orders{?page,size,sort}", "templated": true})
    );
    let v = get(&app, "/orders/search").await.json();
    assert_eq!(
        v["_links"]["findByCustomerId"],
        json!({"href": "http://orders/orders/search/customerId{?custId}", "templated": true})
    );
}

#[tokio::test]
async fn get_and_delete_missing_order() {
    let (_up, app, _store) = happy_setup().await;
    let r = get(&app, "/orders/6b0b731c2d96bf000641a199").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.text.is_empty());
    let r = call(
        &app,
        Request::delete("/orders/nope").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_order() {
    let (up, app, _store) = happy_setup().await;
    let id = post_json(&app, "/orders", &up.order_request()).await.json()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = call(
        &app,
        Request::delete(format!("/orders/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        get(&app, &format!("/orders/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
}

fn assert_error(r: &Resp, status: u16, exception: &str, message: &str) {
    assert_eq!(r.status.as_u16(), status, "{}", r.text);
    let v = r.json();
    assert_eq!(v["status"], status);
    assert_eq!(v["exception"], exception);
    assert_eq!(v["message"], message);
    assert_eq!(v["path"], "/orders");
    assert!(v["timestamp"].is_i64());
    assert!(v["error"].is_string());
}

#[tokio::test]
async fn payment_declined_is_406() {
    let up = Upstreams::start().await;
    up.mount_user_and_carts(items()).await;
    up.mount_payment(ResponseTemplate::new(200).set_body_json(
        json!({"authorised": false, "message": "Payment declined: amount exceeds 100.00"}),
    ))
    .await;
    up.mount_shipping().await;
    let store = Store::memory();
    let app = test_app(up.config(T), store.clone());

    let r = post_json(&app, "/orders", &up.order_request()).await;
    assert_error(
        &r,
        406,
        "works.weave.socks.orders.controllers.OrdersController$PaymentDeclinedException",
        "Payment declined: amount exceeds 100.00",
    );
    assert_eq!(r.json()["error"], "Not Acceptable");
    // Nothing shipped, nothing stored.
    let reqs = up.server.received_requests().await.unwrap();
    assert!(!reqs.iter().any(|r| r.url.path() == "/shipping"));
    assert_eq!(store.find_page(0, 20, &[]).await.unwrap().1, 0);
}

#[tokio::test]
async fn empty_payment_response_is_406() {
    let up = Upstreams::start().await;
    up.mount_user_and_carts(items()).await;
    up.mount_payment(ResponseTemplate::new(200)).await;
    let app = test_app(up.config(T), Store::memory());
    let r = post_json(&app, "/orders", &up.order_request()).await;
    assert_error(
        &r,
        406,
        "works.weave.socks.orders.controllers.OrdersController$PaymentDeclinedException",
        "Unable to parse authorisation packet",
    );
}

#[tokio::test]
async fn missing_links_is_406() {
    let up = Upstreams::start().await;
    let app = test_app(up.config(T), Store::memory());
    let mut req = up.order_request();
    req["card"] = Value::Null;
    let r = post_json(&app, "/orders", &req).await;
    assert_error(
        &r,
        406,
        "works.weave.socks.orders.controllers.OrdersController$InvalidOrderException",
        "Invalid order request. Order requires customer, address, card and items.",
    );
    let r = post_json(
        &app,
        "/orders",
        &json!({"customer": "http://user/customers/x"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_ACCEPTABLE);
}

#[tokio::test]
async fn malformed_body_is_400() {
    let up = Upstreams::start().await;
    let app = test_app(up.config(T), Store::memory());
    let r = call(
        &app,
        Request::post("/orders")
            .header("content-type", "application/json")
            .body(Body::from("garbage"))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        r.json()["exception"],
        "org.springframework.http.converter.HttpMessageNotReadableException"
    );

    let r = call(
        &app,
        Request::post("/orders")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from("{}"))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        r.json()["message"]
            .as_str()
            .unwrap()
            .starts_with("No suitable HttpMessageConverter")
    );
}

#[tokio::test]
async fn upstream_error_is_500() {
    let up = Upstreams::start().await;
    // No mocks: wiremock answers 404 for everything.
    let app = test_app(up.config(T), Store::memory());
    let r = post_json(&app, "/orders", &up.order_request()).await;
    assert_error(
        &r,
        500,
        "java.lang.IllegalStateException",
        "Unable to create order due to unspecified IO error.",
    );

    // Connection refused.
    let mut req = up.order_request();
    req["items"] = json!("http://127.0.0.1:1/carts/x/items");
    let r = post_json(&app, "/orders", &req).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        r.json()["message"],
        "Unable to create order due to unspecified IO error."
    );
}

#[tokio::test]
async fn shipping_error_is_500() {
    let up = Upstreams::start().await;
    up.mount_user_and_carts(items()).await;
    up.mount_payment(authorised()).await;
    let store = Store::memory();
    let app = test_app(up.config(T), store.clone());
    let r = post_json(&app, "/orders", &up.order_request()).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(store.find_page(0, 20, &[]).await.unwrap().1, 0);
}

#[tokio::test]
async fn slow_upstream_is_timeout_500() {
    let up = Upstreams::start().await;
    up.mount_user_and_carts(items()).await;
    up.mount_payment(authorised().set_delay(Duration::from_secs(2)))
        .await;
    up.mount_shipping().await;
    let app = test_app(up.config(Duration::from_millis(300)), Store::memory());
    let started = std::time::Instant::now();
    let r = post_json(&app, "/orders", &up.order_request()).await;
    assert_error(
        &r,
        500,
        "java.lang.IllegalStateException",
        "Unable to create order due to timeout from one of the services.",
    );
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn health_and_metrics() {
    let (up, app, _store) = happy_setup().await;
    let r = get(&app, "/health").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.content_type.as_deref(),
        Some("application/json;charset=UTF-8")
    );
    let v = r.json();
    let h = v["health"].as_array().unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0]["service"], "orders");
    assert_eq!(h[0]["status"], "OK");
    assert_eq!(h[1]["service"], "orders-db");
    assert_eq!(h[1]["status"], "OK");
    let date = h[0]["date"].as_str().unwrap();
    assert!(date.ends_with('Z') && date.len() == 24, "{date}");

    post_json(&app, "/orders", &up.order_request()).await;
    get(&app, "/orders/abc").await;
    get(&app, "/no/such/route").await;

    let r = get(&app, "/metrics").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.content_type.unwrap().starts_with("text/plain"));
    let m = r.text;
    assert!(m.contains("# TYPE request_duration_seconds histogram"));
    assert!(m.contains(
        r#"request_duration_seconds_count{method="POST",path="/orders",service="orders",status_code="201"} 1"#
    ), "{m}");
    assert!(m.contains(
        r#"request_duration_seconds_count{method="GET",path="/orders/{id}",service="orders",status_code="404"} 1"#
    ), "{m}");
    assert!(m.contains(
        r#"request_duration_seconds_count{method="GET",path="/health",service="orders",status_code="200"} 1"#
    ));
    assert!(m.contains(r#"le="0.005""#) && m.contains(r#"le="10""#));
    assert!(!m.contains("/no/such/route"));
    assert!(!m.contains(r#"path="/metrics""#));
}
