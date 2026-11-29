use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};

use crate::models::CustomerOrder;

/// Wrap a single order in Spring Data REST / HAL shape.
pub fn order_resource(order: &CustomerOrder, base: &str) -> Value {
    let id = order.public_id();
    let href = format!("{}/orders/{}", base.trim_end_matches('/'), id);
    let mut body = order_body(order);
    body["_links"] = json!({
        "self": { "href": href },
        "order": { "href": href },
    });
    body
}

/// Collection HAL document used by `GET /orders` and search endpoints.
/// Front-end reads `_embedded.customerOrders`.
pub fn orders_collection(orders: &[CustomerOrder], base: &str, self_href: &str) -> Value {
    let embedded: Vec<Value> = orders.iter().map(|o| order_resource(o, base)).collect();
    let total = embedded.len();
    json!({
        "_embedded": {
            "customerOrders": embedded
        },
        "_links": {
            "self": { "href": self_href },
            "profile": { "href": format!("{}/profile/orders", base.trim_end_matches('/')) },
            "search": { "href": format!("{}/orders/search", base.trim_end_matches('/')) }
        },
        "page": {
            "size": if total == 0 { 20 } else { total },
            "totalElements": total,
            "totalPages": if total == 0 { 0 } else { 1 },
            "number": 0
        }
    })
}

/// Search HAL document (no paging metadata required by the front-end).
pub fn search_collection(orders: &[CustomerOrder], base: &str, self_href: &str) -> Value {
    let embedded: Vec<Value> = orders.iter().map(|o| order_resource(o, base)).collect();
    json!({
        "_embedded": {
            "customerOrders": embedded
        },
        "_links": {
            "self": { "href": self_href }
        }
    })
}

fn order_body(order: &CustomerOrder) -> Value {
    // Expose `id` (Spring Data REST with exposeIds / POST response) plus entity fields.
    // Round money to 2dp so f32/BSON round-trips don't leak binary float noise.
    let items: Vec<Value> = order
        .items
        .iter()
        .map(|i| {
            json!({
                "id": i.id,
                "itemId": i.item_id,
                "quantity": i.quantity,
                "unitPrice": round2(i.unit_price),
            })
        })
        .collect();
    json!({
        "id": order.public_id(),
        "customerId": order.customer_id,
        "customer": order.customer,
        "address": order.address,
        "card": order.card,
        "items": items,
        "shipment": order.shipment,
        "date": format_date(order.date),
        "total": round2(order.total),
    })
}

fn round2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

/// Prefer ISO-8601; also readable by JS `Date`.
fn format_date(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Helper used when serializing POST 201 bodies (same shape as GET item).
pub fn created_order(order: &CustomerOrder, base: &str) -> Value {
    order_resource(order, base)
}

#[derive(Debug, Serialize)]
pub struct Link {
    pub href: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::*;
    use chrono::TimeZone;

    fn sample_order() -> CustomerOrder {
        CustomerOrder {
            id: Some("abc123".into()),
            customer_id: "cust1".into(),
            customer: Customer {
                id: Some("cust1".into()),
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
                quantity: 1,
                unit_price: 10.0,
            }],
            shipment: Shipment {
                id: "ship-1".into(),
                name: "cust1".into(),
            },
            date: Utc.with_ymd_and_hms(2024, 1, 2, 3, 4, 5).unwrap(),
            total: 14.99,
        }
    }

    #[test]
    fn embedded_key_is_customer_orders() {
        let doc = orders_collection(&[sample_order()], "http://orders", "http://orders/orders");
        assert!(doc["_embedded"]["customerOrders"].is_array());
        assert_eq!(doc["_embedded"]["customerOrders"][0]["id"], "abc123");
        assert_eq!(
            doc["_embedded"]["customerOrders"][0]["_links"]["self"]["href"],
            "http://orders/orders/abc123"
        );
        assert_eq!(
            doc["_embedded"]["customerOrders"][0]["_links"]["order"]["href"],
            "http://orders/orders/abc123"
        );
    }

    #[test]
    fn search_uses_embedded() {
        let doc = search_collection(
            &[sample_order()],
            "http://orders",
            "http://orders/orders/search/customerId?custId=cust1",
        );
        assert_eq!(doc["_embedded"]["customerOrders"].as_array().unwrap().len(), 1);
    }
}
