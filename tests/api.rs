mod common;

use bson::Bson;
use common::{Harness, CUSTOMER_ID};
use orders::model::{CustomerOrder, Item, ORDER_CLASS};
use orders::store::Store;
use serde_json::{json, Value};
use std::time::Duration;

fn memory_harness_store() -> Store {
    Store::memory()
}

fn memory_docs(h: &Harness) -> Vec<bson::Document> {
    match h.state.store() {
        Store::Memory(m) => m.documents(),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn creates_order_like_java() {
    let h = Harness::start(memory_harness_store(), Duration::from_secs(5)).await;
    let (status, body, ct) = h.post_order(&h.order_request("small")).await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(ct.as_deref(), Some("application/hal+json;charset=UTF-8"));
    // Jackson pretty printing and float formatting.
    assert!(body.contains("\n  \"total\" : 40.309998\n}"), "{body}");
    assert!(body.contains("\"unitPrice\" : 17.32"), "{body}");
    assert!(body.starts_with("{\n  \"id\" : \""), "{body}");

    let v: Value = serde_json::from_str(&body).unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 24);
    assert_eq!(v["customerId"], json!(CUSTOMER_ID));
    assert_eq!(
        v["customer"],
        json!({"id": null, "firstName": "User", "lastName": "Name", "username": "user", "addresses": [], "cards": []})
    );
    assert_eq!(
        v["address"],
        json!({"id": null, "number": "246", "street": "Whitelees Road", "city": "Glasgow", "postcode": "G67 3DL", "country": "United Kingdom"})
    );
    assert_eq!(v["card"], json!({"id": null, "longNum": "5544154011345918", "expires": "08/19", "ccv": "958"}));
    assert_eq!(v["items"][0]["id"], json!("6b0b74af7e3e3c0007a5f399"));
    assert_eq!(v["items"][1]["unitPrice"].as_f64().unwrap() as f32, 17.32f32);
    assert_eq!(v["shipment"]["name"], json!(CUSTOMER_ID));
    let date = v["date"].as_str().unwrap();
    assert!(date.ends_with("+0000") && date.len() == 28, "{date}");

    // Payment got the computed amount (incl. 4.99 shipping) and the entities.
    let payments = h.mock.payments.lock().unwrap().clone();
    assert_eq!(payments.len(), 1);
    assert_eq!(payments[0]["amount"].as_f64().unwrap() as f32, 40.309998f32);
    assert_eq!(payments[0]["customer"]["username"], json!("user"));
    assert_eq!(payments[0]["address"]["postcode"], json!("G67 3DL"));
    assert_eq!(payments[0]["card"]["longNum"], json!("5544154011345918"));
    // Shipping got a Shipment named after the customer id; its response is stored.
    let shipments = h.mock.shipments.lock().unwrap().clone();
    assert_eq!(shipments.len(), 1);
    assert_eq!(shipments[0]["name"], json!(CUSTOMER_ID));
    assert_eq!(v["shipment"]["id"], shipments[0]["id"]);

    // Persisted with the Spring Data layout.
    let docs = memory_docs(&h);
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].get_str("_class").unwrap(), ORDER_CLASS);
    assert!(matches!(docs[0].get("_id"), Some(Bson::ObjectId(_))));
    assert!(matches!(docs[0].get("date"), Some(Bson::DateTime(_))));

    // Readable through the HAL endpoints.
    let (status, got) = h.get(&format!("/orders/{id}")).await;
    assert_eq!(status, 200);
    let g: Value = serde_json::from_str(&got).unwrap();
    assert!(g.get("id").is_none());
    assert!(g["customer"].get("id").is_none());
    assert!(g["items"][0].get("id").is_none());
    assert_eq!(g["total"].as_f64().unwrap() as f32, 40.309998f32);
    assert_eq!(g["_links"]["self"]["href"], json!(format!("http://orders/orders/{id}")));
    assert_eq!(g["_links"]["order"]["href"], json!(format!("http://orders/orders/{id}")));

    let (_, search) = h
        .get(&format!("/orders/search/customerId?sort=date&custId={CUSTOMER_ID}"))
        .await;
    let s: Value = serde_json::from_str(&search).unwrap();
    assert_eq!(s["_embedded"]["customerOrders"].as_array().unwrap().len(), 1);
    assert_eq!(
        s["_links"]["self"]["href"],
        json!(format!("http://orders/orders/search/customerId?sort=date&custId={CUSTOMER_ID}"))
    );
    assert!(s.get("page").is_none());
}

#[tokio::test]
async fn payment_declined_returns_406_and_stores_nothing() {
    let h = Harness::start(memory_harness_store(), Duration::from_secs(5)).await;
    let (status, body, ct) = h.post_order(&h.order_request("big")).await;
    assert_eq!(status, 406);
    assert_eq!(ct.as_deref(), Some("application/hal+json;charset=UTF-8"));
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["status"], json!(406));
    assert_eq!(v["error"], json!("Not Acceptable"));
    assert_eq!(
        v["exception"],
        json!("works.weave.socks.orders.controllers.OrdersController$PaymentDeclinedException")
    );
    assert_eq!(v["message"], json!("Payment declined: amount exceeds 100.00"));
    assert_eq!(v["path"], json!("/orders"));
    assert!(v["timestamp"].as_i64().unwrap() > 0);
    assert_eq!(h.mock.payments.lock().unwrap()[0]["amount"].as_f64().unwrap() as f32, 122.979996f32);
    assert!(h.mock.shipments.lock().unwrap().is_empty());
    assert!(memory_docs(&h).is_empty());
}

#[tokio::test]
async fn empty_payment_response_is_a_decline() {
    let h = Harness::start(memory_harness_store(), Duration::from_secs(5)).await;
    h.mock.empty_payment_body.store(true, std::sync::atomic::Ordering::Relaxed);
    let (status, body, _) = h.post_order(&h.order_request("small")).await;
    assert_eq!(status, 406);
    assert!(body.contains("\"message\":\"Unable to parse authorisation packet\""), "{body}");
}

#[tokio::test]
async fn rejects_invalid_requests() {
    let h = Harness::start(memory_harness_store(), Duration::from_secs(5)).await;
    let (status, body, _) = h.post_order(&json!({"customer": "http://user/customers/1"})).await;
    assert_eq!(status, 406);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["exception"],
        json!("works.weave.socks.orders.controllers.OrdersController$InvalidOrderException")
    );
    assert_eq!(
        v["message"],
        json!("Invalid order request. Order requires customer, address, card and items.")
    );

    let resp = h
        .http
        .post(format!("{}/orders", h.orders))
        .header("content-type", "application/json")
        .body("{bad")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
    assert!(resp.text().await.unwrap().contains("HttpMessageNotReadableException"));

    let resp = h
        .http
        .post(format!("{}/orders", h.orders))
        .header("content-type", "text/plain")
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
    assert!(resp.text().await.unwrap().contains("No suitable HttpMessageConverter"));
}

#[tokio::test]
async fn downstream_errors_map_to_java_messages() {
    let h = Harness::start(memory_harness_store(), Duration::from_secs(1)).await;
    let (status, body, _) = h.post_order(&h.order_request_for("unknown", "small")).await;
    assert_eq!(status, 500);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["exception"], json!("java.lang.IllegalStateException"));
    assert_eq!(v["message"], json!("Unable to create order due to unspecified IO error."));

    let (status, body, _) = h.post_order(&h.order_request("slow")).await;
    assert_eq!(status, 500);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["message"],
        json!("Unable to create order due to timeout from one of the services.")
    );
    assert!(h.mock.payments.lock().unwrap().is_empty());
}

fn seeded_order(id: &str, customer: &str, date: i64, price: f32) -> CustomerOrder {
    CustomerOrder {
        id: Some(id.to_string()),
        customer_id: Some(customer.to_string()),
        items: Some(vec![Item { id: None, item_id: Some("x".into()), quantity: 1, unit_price: price }]),
        date: Some(date),
        total: price + 4.99,
        ..Default::default()
    }
}

#[tokio::test]
async fn hal_listing_and_paging() {
    let store = Store::memory();
    if let Store::Memory(m) = &store {
        m.insert_document(seeded_order("000000000000000000000001", "c1", 1_000, 1.0).to_document());
        m.insert_document(seeded_order("000000000000000000000002", "c1", 2_000, 2.0).to_document());
        m.insert_document(seeded_order("000000000000000000000003", "c2", 3_000, 3.0).to_document());
    }
    let h = Harness::start(store, Duration::from_secs(5)).await;

    let (status, body) = h.get("/orders").await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["_embedded"]["customerOrders"].as_array().unwrap().len(), 3);
    assert_eq!(
        v["_links"],
        json!({
            "self": {"href": "http://orders/orders"},
            "profile": {"href": "http://orders/profile/orders"},
            "search": {"href": "http://orders/orders/search"}
        })
    );
    assert_eq!(v["page"], json!({"size": 20, "totalElements": 3, "totalPages": 1, "number": 0}));
    assert!(body.ends_with("\"page\" : {\n    \"size\" : 20,\n    \"totalElements\" : 3,\n    \"totalPages\" : 1,\n    \"number\" : 0\n  }\n}"));

    let (_, body) = h.get("/orders?sort=date,desc&size=1&page=1").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    let orders = v["_embedded"]["customerOrders"].as_array().unwrap();
    assert_eq!(orders.len(), 1);
    assert_eq!(
        orders[0]["_links"]["self"]["href"],
        json!("http://orders/orders/000000000000000000000002")
    );
    let rels: Vec<&String> = v["_links"].as_object().unwrap().keys().collect();
    assert_eq!(rels, ["first", "prev", "self", "next", "last", "profile", "search"]);
    assert_eq!(v["_links"]["first"]["href"], json!("http://orders/orders?page=0&size=1&sort=date,desc"));
    assert_eq!(v["_links"]["prev"]["href"], json!("http://orders/orders?page=0&size=1&sort=date,desc"));
    assert_eq!(v["_links"]["next"]["href"], json!("http://orders/orders?page=2&size=1&sort=date,desc"));
    assert_eq!(v["_links"]["last"]["href"], json!("http://orders/orders?page=2&size=1&sort=date,desc"));
    assert_eq!(v["page"], json!({"size": 1, "totalElements": 3, "totalPages": 3, "number": 1}));

    // Search ignores sort (List query method) and keeps natural order.
    let (_, body) = h.get("/orders/search/customerId?sort=date,desc&custId=c1").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    let hrefs: Vec<&str> = v["_embedded"]["customerOrders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["_links"]["self"]["href"].as_str().unwrap())
        .collect();
    assert_eq!(
        hrefs,
        ["http://orders/orders/000000000000000000000001", "http://orders/orders/000000000000000000000002"]
    );

    let (_, body) = h.get("/orders/search/customerId?custId=nobody").await;
    assert_eq!(
        body,
        "{\n  \"_embedded\" : {\n    \"customerOrders\" : [ ]\n  },\n  \"_links\" : {\n    \"self\" : {\n      \"href\" : \"http://orders/orders/search/customerId?custId=nobody\"\n    }\n  }\n}"
    );

    let (_, body) = h.get("/orders/search").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["_links"]["findByCustomerId"],
        json!({"href": "http://orders/orders/search/customerId{?custId}", "templated": true})
    );
    let (_, body) = h.get("/").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["_links"]["customerOrders"],
        json!({"href": "http://orders/orders{?page,size,sort}", "templated": true})
    );
}

#[tokio::test]
async fn get_and_delete_by_id() {
    let store = Store::memory();
    if let Store::Memory(m) = &store {
        m.insert_document(seeded_order("000000000000000000000009", "c1", 1_000, 1.0).to_document());
    }
    let h = Harness::start(store, Duration::from_secs(5)).await;
    let (status, body) = h.get("/orders/doesnotexist").await;
    assert_eq!((status.as_u16(), body.as_str()), (404, ""));
    let (status, _) = h.get("/orders/000000000000000000000009").await;
    assert_eq!(status, 200);
    let resp = h
        .http
        .delete(format!("{}/orders/000000000000000000000009", h.orders))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204);
    let (status, _) = h.get("/orders/000000000000000000000009").await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn health_metrics_and_errors() {
    let h = Harness::start(Store::memory(), Duration::from_secs(5)).await;
    let resp = h.http.get(format!("{}/health", h.orders)).send().await.unwrap();
    assert_eq!(
        resp.headers()["content-type"].to_str().unwrap(),
        "application/json;charset=UTF-8"
    );
    let v: Value = resp.json().await.unwrap();
    assert_eq!(v["health"][0]["service"], json!("orders"));
    assert_eq!(v["health"][0]["status"], json!("OK"));
    assert_eq!(v["health"][1]["service"], json!("orders-db"));
    assert_eq!(v["health"][1]["status"], json!("OK"));
    assert!(v["health"][1]["date"].as_str().unwrap().ends_with('Z'));

    if let Store::Memory(m) = h.state.store() {
        m.set_healthy(false);
    }
    let v: Value = h.http.get(format!("{}/health", h.orders)).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["health"][1]["status"], json!("err"));

    let (status, _, _) = h.post_order(&h.order_request("small")).await;
    assert_eq!(status, 201);
    h.get("/orders/search/customerId?custId=x").await;
    h.get("/orders/000000000000000000000000").await;

    let (status, body) = h.get("/nonexistent").await;
    assert_eq!(status, 404);
    assert!(body.contains("\"message\":\"No message available\""));
    let resp = h.http.put(format!("{}/health", h.orders)).send().await.unwrap();
    assert_eq!(resp.status(), 405);
    assert!(resp.text().await.unwrap().contains("Request method 'PUT' not supported"));

    let resp = h.http.get(format!("{}/metrics", h.orders)).send().await.unwrap();
    assert_eq!(
        resp.headers()["content-type"].to_str().unwrap(),
        "text/plain; version=0.0.4; charset=utf-8"
    );
    let text = resp.text().await.unwrap();
    assert!(text.contains("# TYPE request_duration_seconds histogram"));
    for needle in [
        r#"method="POST",route="/orders",service="orders",status_code="201""#,
        r#"method="GET",route="/health",service="orders",status_code="200""#,
        r#"method="GET",route="/{repository}/{id}/{property}",service="orders",status_code="200""#,
        r#"method="GET",route="/{repository}/{id}",service="orders",status_code="404""#,
    ] {
        assert!(text.contains(needle), "missing {needle} in\n{text}");
    }
    assert!(!text.contains(r#"route="/metrics""#));
}
