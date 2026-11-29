//! Integration tests against a real MongoDB. Set ORDERS_TEST_MONGO_URI, e.g.
//! `ORDERS_TEST_MONGO_URI=mongodb://127.0.0.1:18092/orders_rs_it cargo test`.
//! Skipped (pass trivially) when the variable is unset.

mod common;

use bson::{doc, Bson};
use common::{Harness, CUSTOMER_ID};
use orders::model::{CustomerOrder, ORDER_CLASS};
use orders::mongo::MongoClient;
use orders::store::{Store, COLLECTION};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// Each test gets its own database so tests can run in parallel.
async fn client(suffix: &str) -> Option<Arc<MongoClient>> {
    let uri = std::env::var("ORDERS_TEST_MONGO_URI").ok()?;
    let (address, database) = orders::mongo::parse_uri(&uri).expect("valid uri");
    let client = MongoClient::new(address, format!("{database}_{suffix}"), Duration::from_secs(5));
    client.drop_collection(COLLECTION).await.expect("drop collection");
    Some(Arc::new(client))
}

#[tokio::test]
async fn mongo_round_trip_through_api() {
    let Some(mongo) = client("api").await else {
        eprintln!("ORDERS_TEST_MONGO_URI not set; skipping");
        return;
    };
    let info = mongo.ping().await.expect("buildInfo");
    eprintln!(
        "MongoDB {} (maxWireVersion {})",
        info.get_str("version").unwrap_or("?"),
        mongo.max_wire_version()
    );

    let h = Harness::start(Store::Mongo(mongo.clone()), Duration::from_secs(5)).await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        let (status, body, _) = h.post_order(&h.order_request("small")).await;
        assert_eq!(status, 201, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        ids.push(v["id"].as_str().unwrap().to_string());
    }

    // Raw document layout as written by Spring Data MongoDB.
    let docs = mongo.find(COLLECTION, doc! {}, None, 0, None).await.unwrap();
    assert_eq!(docs.len(), 3);
    let d = &docs[0];
    assert!(matches!(d.get("_id"), Some(Bson::ObjectId(_))));
    assert_eq!(d.get_str("_class").unwrap(), ORDER_CLASS);
    assert_eq!(d.get_document("customer").unwrap().get("_id"), Some(&Bson::Null));
    assert!(matches!(d.get("date"), Some(Bson::DateTime(_))));
    assert!(matches!(d.get("total"), Some(Bson::Double(_))));
    let item = d.get_array("items").unwrap()[0].as_document().unwrap();
    assert!(matches!(item.get("_id"), Some(Bson::ObjectId(_))));
    assert_eq!(item.get("quantity"), Some(&Bson::Int32(1)));

    let (status, body) = h.get(&format!("/orders/{}", ids[1])).await;
    assert_eq!(status, 200);
    assert!(body.contains("\"total\" : 40.309998"), "{body}");

    let (_, body) = h.get("/orders?size=2&page=0&sort=date,desc").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["page"]["totalElements"], 3);
    assert_eq!(v["page"]["totalPages"], 2);
    let first = v["_embedded"]["customerOrders"][0]["_links"]["self"]["href"].as_str().unwrap();
    assert!(first.ends_with(&ids[2]), "{first}");

    let (_, body) = h.get(&format!("/orders/search/customerId?custId={CUSTOMER_ID}")).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["_embedded"]["customerOrders"].as_array().unwrap().len(), 3);

    let (status, _) = h.get("/orders/ffffffffffffffffffffffff").await;
    assert_eq!(status, 404);
    let v: Value = h.http.get(format!("{}/health", h.orders)).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["health"][1]["status"], "OK");

    let store = Store::Mongo(mongo.clone());
    assert!(store.delete_by_id(&ids[0]).await.unwrap());
    assert!(!store.delete_by_id(&ids[0]).await.unwrap());
    assert_eq!(mongo.count(COLLECTION, doc! {}).await.unwrap(), 2);
}

#[tokio::test]
async fn reads_documents_written_by_java() {
    let Some(mongo) = client("java").await else {
        eprintln!("ORDERS_TEST_MONGO_URI not set; skipping");
        return;
    };
    // Shape copied from a document the Java service wrote to baseline-orders-db.
    let java_doc = doc! {
        "_id": bson::oid::ObjectId::parse_str("6b0b7425166c11000708ebb9").unwrap(),
        "_class": ORDER_CLASS,
        "customerId": "57a98d98e4b00679b4a830b2",
        "customer": { "_id": Bson::Null, "firstName": "User", "lastName": "Name", "username": "user", "addresses": [], "cards": [] },
        "address": { "_id": Bson::Null, "number": "246", "street": "Whitelees Road", "city": "Glasgow", "postcode": "G67 3DL", "country": "United Kingdom" },
        "card": { "_id": Bson::Null, "longNum": "5544154011345918", "expires": "08/19", "ccv": "958" },
        "items": [ { "_id": bson::oid::ObjectId::parse_str("6b0b74257e3e3c0007a5f389").unwrap(), "itemId": "3395a43e-2d88-40de-b95f-e00e1502085b", "quantity": 1, "unitPrice": 18.0 } ],
        "shipment": { "_id": "9368b5cc-9b02-4e61-bd23-5020ce307b33", "name": "57a98d98e4b00679b4a830b2" },
        "date": bson::DateTime::from_millis(1_795_912_741_952),
        "total": 22.989999771118164f64,
    };
    mongo.insert_one(COLLECTION, java_doc).await.unwrap();
    let store = Store::Mongo(mongo);
    let order: CustomerOrder = store.find_by_id("6b0b7425166c11000708ebb9").await.unwrap().unwrap();
    assert_eq!(order.total.to_string(), "22.99");
    assert_eq!(order.items.as_ref().unwrap()[0].id.as_deref(), Some("6b0b74257e3e3c0007a5f389"));
    assert_eq!(order.shipment.as_ref().unwrap().id.as_deref(), Some("9368b5cc-9b02-4e61-bd23-5020ce307b33"));
    let json = orders::json::to_jackson_pretty(&orders::model::OrderJson::hal(&order, "http://orders"));
    assert!(json.contains("\"date\" : \"2026-11-29T00:39:01.952+0000\""), "{json}");
    assert!(json.contains("\"unitPrice\" : 18.0"));
}
