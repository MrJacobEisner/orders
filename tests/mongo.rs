//! Tests against a real MongoDB. Skipped unless `ORDERS_TEST_MONGO_URI` is set, e.g.
//!
//! ```sh
//! docker run -d --rm --name orders-test-mongo -p 18217:27017 mongo:4.4
//! ORDERS_TEST_MONGO_URI=mongodb://127.0.0.1:18217/orders_test cargo test --test mongo
//! ```

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::*;
use mongodb::bson::{Bson, Document, doc, oid::ObjectId};
use orders::Store;
use serde_json::json;

fn mongo_uri() -> Option<String> {
    std::env::var("ORDERS_TEST_MONGO_URI")
        .ok()
        .filter(|s| !s.is_empty())
}

async fn raw_collection(uri: &str) -> mongodb::Collection<Document> {
    let opts = mongodb::options::ClientOptions::parse(uri).await.unwrap();
    let db = opts
        .default_database
        .clone()
        .unwrap_or_else(|| "data".into());
    let client = mongodb::Client::with_options(opts).unwrap();
    client.database(&db).collection("customerOrder")
}

#[tokio::test]
async fn mongo_round_trip_and_java_compatibility() {
    let Some(uri) = mongo_uri() else {
        eprintln!("ORDERS_TEST_MONGO_URI not set; skipping");
        return;
    };
    let raw = raw_collection(&uri).await;
    raw.drop().await.unwrap();

    let up = Upstreams::start().await;
    up.mount_user_and_carts(json!([
        {"id": "6b0b730911f7c60007ca78ba", "itemId": "3395a43e", "quantity": 2, "unitPrice": 18.0}
    ]))
    .await;
    up.mount_payment(authorised()).await;
    up.mount_shipping().await;
    let store = Store::mongo(&uri).await.unwrap();
    let app = test_app(up.config(Duration::from_secs(5)), store);

    let h = get(&app, "/health").await.json();
    assert_eq!(h["health"][1]["status"], "OK");

    let r = post_json(&app, "/orders", &up.order_request()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let id = r.json()["id"].as_str().unwrap().to_string();

    // Stored document has the Java/Spring Data layout.
    let d = raw
        .find_one(doc! {"_id": ObjectId::parse_str(&id).unwrap()})
        .await
        .unwrap()
        .expect("stored");
    assert_eq!(
        d.get_str("_class").unwrap(),
        "works.weave.socks.orders.entities.CustomerOrder"
    );
    assert_eq!(d.get_str("customerId").unwrap(), CUSTOMER_ID);
    assert_eq!(
        d.get_document("customer").unwrap().get("_id"),
        Some(&Bson::Null)
    );
    let item = d.get_array("items").unwrap()[0]
        .as_document()
        .unwrap()
        .clone();
    assert!(matches!(item.get("_id"), Some(Bson::ObjectId(_))));
    assert_eq!(item.get_i32("quantity").unwrap(), 2);
    assert_eq!(item.get_f64("unitPrice").unwrap(), 18.0);
    assert!(matches!(d.get("date"), Some(Bson::DateTime(_))));
    assert_eq!(d.get_f64("total").unwrap(), 40.98999786376953);
    assert!(d.get_document("shipment").unwrap().get_str("_id").is_ok());

    // A document as written by the Java service is served correctly.
    let java_id = ObjectId::new();
    raw.insert_one(doc! {
        "_id": java_id,
        "_class": "works.weave.socks.orders.entities.CustomerOrder",
        "customerId": "javacustomer",
        "customer": {"_id": Bson::Null, "firstName": "User", "lastName": "Name", "username": "user", "addresses": [], "cards": []},
        "address": {"_id": Bson::Null, "number": "246", "street": "Whitelees Road", "city": "Glasgow", "postcode": "G67 3DL", "country": "United Kingdom"},
        "card": {"_id": Bson::Null, "longNum": "5544154011345918", "expires": "08/19", "ccv": "958"},
        "items": [{"_id": ObjectId::new(), "itemId": "a0a4f044", "quantity": 1, "unitPrice": 7.989999771118164_f64}],
        "shipment": {"_id": "3b74dda7-e7ce-4811-b6d0-5eb36bdcde2d", "name": "javacustomer"},
        "date": mongodb::bson::DateTime::from_millis(1_470_000_000_123),
        "total": 12.979999542236328_f64,
    })
    .await
    .unwrap();
    let r = get(&app, &format!("/orders/{}", java_id.to_hex())).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text.contains("\"unitPrice\" : 7.99"), "{}", r.text);
    assert!(r.text.contains("\"total\" : 12.98"));
    assert!(
        r.text
            .contains("\"date\" : \"2016-07-31T21:20:00.123+0000\"")
    );

    let s = get(
        &app,
        "/orders/search/customerId?custId=javacustomer&sort=date",
    )
    .await
    .json();
    assert_eq!(
        s["_embedded"]["customerOrders"].as_array().unwrap().len(),
        1
    );

    let p = get(&app, "/orders?size=1&sort=date,desc").await.json();
    assert_eq!(p["page"]["totalElements"], 2);
    assert_eq!(p["page"]["totalPages"], 2);
    // Most recent first: the order created above sorts before the 2016 one.
    let first = &p["_embedded"]["customerOrders"].as_array().unwrap()[0];
    assert_eq!(
        first["_links"]["self"]["href"],
        format!("http://orders/orders/{id}")
    );
    let p = get(&app, "/orders?size=1&sort=date").await.json();
    let first = &p["_embedded"]["customerOrders"].as_array().unwrap()[0];
    assert_eq!(
        first["_links"]["self"]["href"],
        format!("http://orders/orders/{}", java_id.to_hex())
    );
    assert_eq!(
        p["_links"]["next"]["href"],
        "http://orders/orders?page=1&size=1&sort=date,asc"
    );

    raw.drop().await.unwrap();
}

#[tokio::test]
async fn health_reports_db_error() {
    // Unreachable database: health still answers 200 with orders-db "err".
    let store = Store::mongo("mongodb://127.0.0.1:1/data?serverSelectionTimeoutMS=300")
        .await
        .unwrap();
    let up = Upstreams::start().await;
    let app = test_app(up.config(Duration::from_secs(1)), store);
    let h = get(&app, "/health").await;
    assert_eq!(h.status, StatusCode::OK);
    let v = h.json();
    assert_eq!(v["health"][0]["status"], "OK");
    assert_eq!(v["health"][1]["status"], "err");
}
