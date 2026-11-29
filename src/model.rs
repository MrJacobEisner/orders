//! Domain entities with the exact JSON and MongoDB layouts of the Java service
//! (`works.weave.socks.orders.entities.*`).
//!
//! JSON: field order follows the Java getters; `null`s are written. The
//! plain JSON form (POST response, payment/shipping requests) includes `id`
//! fields, the HAL form (Spring Data REST) omits every `id`.
//!
//! MongoDB (collection `customerOrder`): `_id` ObjectId + `_class` on the
//! top-level document; nested objects keep their id as `_id` (ObjectId when it
//! is a 24-hex string, otherwise a string, `null` when absent). Other `null`
//! properties are not written. Floats are stored as doubles.

use chrono::{DateTime, Utc};
use mongodb::bson::{oid::ObjectId, Bson, Document};
use serde_json::{Map, Value};

use crate::json::{f32_value, get_f32, get_i32, get_string, opt_str};

pub const ORDER_CLASS: &str = "works.weave.socks.orders.entities.CustomerOrder";
pub const COLLECTION: &str = "customerOrder";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Address {
    pub id: Option<String>,
    pub number: Option<String>,
    pub street: Option<String>,
    pub city: Option<String>,
    pub postcode: Option<String>,
    pub country: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub id: Option<String>,
    pub long_num: Option<String>,
    pub expires: Option<String>,
    pub ccv: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Customer {
    pub id: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub username: Option<String>,
    pub addresses: Vec<Address>,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: Option<String>,
    pub item_id: Option<String>,
    pub quantity: i32,
    pub unit_price: f32,
}

impl Default for Item {
    /// Java `new Item()` defaults: itemId "", quantity 1, unitPrice 0.
    fn default() -> Self {
        Item {
            id: None,
            item_id: Some(String::new()),
            quantity: 1,
            unit_price: 0.0,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shipment {
    pub id: Option<String>,
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CustomerOrder {
    pub id: Option<String>,
    pub customer_id: Option<String>,
    pub customer: Option<Customer>,
    pub address: Option<Address>,
    pub card: Option<Card>,
    pub items: Option<Vec<Item>>,
    pub shipment: Option<Shipment>,
    pub date: Option<DateTime<Utc>>,
    pub total: f32,
}

/// Spring Data REST / Jackson date format used for `CustomerOrder.date`.
pub fn format_date(d: &DateTime<Utc>) -> String {
    d.format("%Y-%m-%dT%H:%M:%S%.3f+0000").to_string()
}

fn put_id(m: &mut Map<String, Value>, ids: bool, id: &Option<String>) {
    if ids {
        m.insert("id".into(), opt_str(id));
    }
}

fn opt_json<T>(v: &Option<T>, f: impl Fn(&T) -> Value) -> Value {
    v.as_ref().map(f).unwrap_or(Value::Null)
}

impl Address {
    pub fn to_json(&self, ids: bool) -> Value {
        let mut m = Map::new();
        put_id(&mut m, ids, &self.id);
        m.insert("number".into(), opt_str(&self.number));
        m.insert("street".into(), opt_str(&self.street));
        m.insert("city".into(), opt_str(&self.city));
        m.insert("postcode".into(), opt_str(&self.postcode));
        m.insert("country".into(), opt_str(&self.country));
        Value::Object(m)
    }

    pub fn from_json(v: &Value) -> Address {
        Address {
            id: get_string(v, "id"),
            number: get_string(v, "number"),
            street: get_string(v, "street"),
            city: get_string(v, "city"),
            postcode: get_string(v, "postcode"),
            country: get_string(v, "country"),
        }
    }

    fn to_bson(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(&self.id));
        put_str(&mut d, "number", &self.number);
        put_str(&mut d, "street", &self.street);
        put_str(&mut d, "city", &self.city);
        put_str(&mut d, "postcode", &self.postcode);
        put_str(&mut d, "country", &self.country);
        d
    }

    fn from_bson(d: &Document) -> Address {
        Address {
            id: id_from_bson(d.get("_id")),
            number: str_from(d, "number"),
            street: str_from(d, "street"),
            city: str_from(d, "city"),
            postcode: str_from(d, "postcode"),
            country: str_from(d, "country"),
        }
    }
}

impl Card {
    pub fn to_json(&self, ids: bool) -> Value {
        let mut m = Map::new();
        put_id(&mut m, ids, &self.id);
        m.insert("longNum".into(), opt_str(&self.long_num));
        m.insert("expires".into(), opt_str(&self.expires));
        m.insert("ccv".into(), opt_str(&self.ccv));
        Value::Object(m)
    }

    pub fn from_json(v: &Value) -> Card {
        Card {
            id: get_string(v, "id"),
            long_num: get_string(v, "longNum"),
            expires: get_string(v, "expires"),
            ccv: get_string(v, "ccv"),
        }
    }

    fn to_bson(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(&self.id));
        put_str(&mut d, "longNum", &self.long_num);
        put_str(&mut d, "expires", &self.expires);
        put_str(&mut d, "ccv", &self.ccv);
        d
    }

    fn from_bson(d: &Document) -> Card {
        Card {
            id: id_from_bson(d.get("_id")),
            long_num: str_from(d, "longNum"),
            expires: str_from(d, "expires"),
            ccv: str_from(d, "ccv"),
        }
    }
}

impl Customer {
    pub fn to_json(&self, ids: bool) -> Value {
        let mut m = Map::new();
        put_id(&mut m, ids, &self.id);
        m.insert("firstName".into(), opt_str(&self.first_name));
        m.insert("lastName".into(), opt_str(&self.last_name));
        m.insert("username".into(), opt_str(&self.username));
        m.insert(
            "addresses".into(),
            Value::Array(self.addresses.iter().map(|a| a.to_json(ids)).collect()),
        );
        m.insert(
            "cards".into(),
            Value::Array(self.cards.iter().map(|c| c.to_json(ids)).collect()),
        );
        Value::Object(m)
    }

    pub fn from_json(v: &Value) -> Customer {
        let list = |k: &str| v.get(k).and_then(|x| x.as_array()).cloned();
        Customer {
            id: get_string(v, "id"),
            first_name: get_string(v, "firstName"),
            last_name: get_string(v, "lastName"),
            username: get_string(v, "username"),
            addresses: list("addresses")
                .map(|a| a.iter().map(Address::from_json).collect())
                .unwrap_or_default(),
            cards: list("cards")
                .map(|a| a.iter().map(Card::from_json).collect())
                .unwrap_or_default(),
        }
    }

    fn to_bson(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(&self.id));
        put_str(&mut d, "firstName", &self.first_name);
        put_str(&mut d, "lastName", &self.last_name);
        put_str(&mut d, "username", &self.username);
        d.insert(
            "addresses",
            self.addresses
                .iter()
                .map(|a| Bson::Document(a.to_bson()))
                .collect::<Vec<_>>(),
        );
        d.insert(
            "cards",
            self.cards
                .iter()
                .map(|c| Bson::Document(c.to_bson()))
                .collect::<Vec<_>>(),
        );
        d
    }

    fn from_bson(d: &Document) -> Customer {
        // Java declares these lists as lazy @DBRef; DBRef entries cannot be
        // resolved here (and never occur in practice), so only embedded
        // documents are read.
        let docs = |k: &str| -> Vec<Document> {
            match d.get(k) {
                Some(Bson::Array(a)) => a
                    .iter()
                    .filter_map(|b| match b {
                        Bson::Document(x) if !x.contains_key("$ref") => Some(x.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => vec![],
            }
        };
        Customer {
            id: id_from_bson(d.get("_id")),
            first_name: str_from(d, "firstName"),
            last_name: str_from(d, "lastName"),
            username: str_from(d, "username"),
            addresses: docs("addresses").iter().map(Address::from_bson).collect(),
            cards: docs("cards").iter().map(Card::from_bson).collect(),
        }
    }
}

impl Item {
    pub fn to_json(&self, ids: bool) -> Value {
        let mut m = Map::new();
        put_id(&mut m, ids, &self.id);
        m.insert("itemId".into(), opt_str(&self.item_id));
        m.insert("quantity".into(), Value::from(self.quantity));
        m.insert("unitPrice".into(), f32_value(self.unit_price));
        Value::Object(m)
    }

    pub fn from_json(v: &Value) -> Item {
        let d = Item::default();
        Item {
            id: get_string(v, "id"),
            item_id: if v.get("itemId").is_some() {
                get_string(v, "itemId")
            } else {
                d.item_id
            },
            quantity: get_i32(v, "quantity").unwrap_or(d.quantity),
            unit_price: get_f32(v, "unitPrice").unwrap_or(d.unit_price),
        }
    }

    fn to_bson(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(&self.id));
        put_str(&mut d, "itemId", &self.item_id);
        d.insert("quantity", Bson::Int32(self.quantity));
        d.insert("unitPrice", Bson::Double(self.unit_price as f64));
        d
    }

    fn from_bson(d: &Document) -> Item {
        Item {
            id: id_from_bson(d.get("_id")),
            item_id: str_from(d, "itemId"),
            quantity: num_from(d, "quantity").map(|f| f as i32).unwrap_or(0),
            unit_price: num_from(d, "unitPrice").map(|f| f as f32).unwrap_or(0.0),
        }
    }
}

impl Shipment {
    pub fn to_json(&self, ids: bool) -> Value {
        let mut m = Map::new();
        put_id(&mut m, ids, &self.id);
        m.insert("name".into(), opt_str(&self.name));
        Value::Object(m)
    }

    pub fn from_json(v: &Value) -> Shipment {
        Shipment {
            id: get_string(v, "id"),
            name: get_string(v, "name"),
        }
    }

    fn to_bson(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(&self.id));
        put_str(&mut d, "name", &self.name);
        d
    }

    fn from_bson(d: &Document) -> Shipment {
        Shipment {
            id: id_from_bson(d.get("_id")),
            name: str_from(d, "name"),
        }
    }
}

impl CustomerOrder {
    /// Plain Jackson rendering (POST /orders response): includes ids.
    pub fn to_json(&self) -> Value {
        self.fields(true)
    }

    /// Spring Data REST rendering: no ids, plus `_links`.
    pub fn to_hal(&self, base: &str) -> Value {
        let mut v = self.fields(false);
        let href = format!("{base}/orders/{}", self.id.as_deref().unwrap_or(""));
        if let Value::Object(m) = &mut v {
            m.insert(
                "_links".into(),
                serde_json::json!({
                    "self": {"href": href},
                    "order": {"href": href},
                }),
            );
        }
        v
    }

    fn fields(&self, ids: bool) -> Value {
        let mut m = Map::new();
        put_id(&mut m, ids, &self.id);
        m.insert("customerId".into(), opt_str(&self.customer_id));
        m.insert(
            "customer".into(),
            opt_json(&self.customer, |c| c.to_json(ids)),
        );
        m.insert(
            "address".into(),
            opt_json(&self.address, |a| a.to_json(ids)),
        );
        m.insert("card".into(), opt_json(&self.card, |c| c.to_json(ids)));
        m.insert(
            "items".into(),
            opt_json(&self.items, |items| {
                Value::Array(items.iter().map(|i| i.to_json(ids)).collect())
            }),
        );
        m.insert(
            "shipment".into(),
            opt_json(&self.shipment, |s| s.to_json(ids)),
        );
        m.insert(
            "date".into(),
            opt_json(&self.date, |d| Value::String(format_date(d))),
        );
        m.insert("total".into(), f32_value(self.total));
        Value::Object(m)
    }

    /// Document as written by Spring Data MongoDB's `MappingMongoConverter`.
    pub fn to_bson(&self) -> Document {
        let mut d = Document::new();
        if let Some(id) = &self.id {
            d.insert("_id", id_to_bson(&Some(id.clone())));
        }
        d.insert("_class", ORDER_CLASS);
        put_str(&mut d, "customerId", &self.customer_id);
        if let Some(c) = &self.customer {
            d.insert("customer", c.to_bson());
        }
        if let Some(a) = &self.address {
            d.insert("address", a.to_bson());
        }
        if let Some(c) = &self.card {
            d.insert("card", c.to_bson());
        }
        if let Some(items) = &self.items {
            d.insert(
                "items",
                items
                    .iter()
                    .map(|i| Bson::Document(i.to_bson()))
                    .collect::<Vec<_>>(),
            );
        }
        if let Some(s) = &self.shipment {
            d.insert("shipment", s.to_bson());
        }
        if let Some(date) = &self.date {
            d.insert(
                "date",
                Bson::DateTime(mongodb::bson::DateTime::from_millis(
                    date.timestamp_millis(),
                )),
            );
        }
        d.insert("total", Bson::Double(self.total as f64));
        d
    }

    pub fn from_bson(d: &Document) -> CustomerOrder {
        let sub = |k: &str| match d.get(k) {
            Some(Bson::Document(x)) => Some(x),
            _ => None,
        };
        CustomerOrder {
            id: id_from_bson(d.get("_id")),
            customer_id: str_from(d, "customerId"),
            customer: sub("customer").map(Customer::from_bson),
            address: sub("address").map(Address::from_bson),
            card: sub("card").map(Card::from_bson),
            items: match d.get("items") {
                Some(Bson::Array(a)) => Some(
                    a.iter()
                        .filter_map(|b| match b {
                            Bson::Document(x) => Some(Item::from_bson(x)),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => None,
            },
            shipment: sub("shipment").map(Shipment::from_bson),
            date: match d.get("date") {
                Some(Bson::DateTime(dt)) => DateTime::from_timestamp_millis(dt.timestamp_millis()),
                _ => None,
            },
            total: num_from(d, "total").map(|f| f as f32).unwrap_or(0.0),
        }
    }
}

/// Spring converts String ids that are valid ObjectIds into ObjectId.
pub fn id_to_bson(id: &Option<String>) -> Bson {
    match id {
        None => Bson::Null,
        Some(s) => match ObjectId::parse_str(s) {
            Ok(oid) if s.len() == 24 => Bson::ObjectId(oid),
            _ => Bson::String(s.clone()),
        },
    }
}

pub fn id_from_bson(b: Option<&Bson>) -> Option<String> {
    match b? {
        Bson::ObjectId(o) => Some(o.to_hex()),
        Bson::String(s) => Some(s.clone()),
        Bson::Int32(i) => Some(i.to_string()),
        Bson::Int64(i) => Some(i.to_string()),
        _ => None,
    }
}

fn put_str(d: &mut Document, k: &str, v: &Option<String>) {
    if let Some(s) = v {
        d.insert(k, s.clone());
    }
}

fn str_from(d: &Document, k: &str) -> Option<String> {
    match d.get(k)? {
        Bson::String(s) => Some(s.clone()),
        Bson::ObjectId(o) => Some(o.to_hex()),
        Bson::Int32(i) => Some(i.to_string()),
        Bson::Int64(i) => Some(i.to_string()),
        Bson::Double(f) => Some(f.to_string()),
        _ => None,
    }
}

fn num_from(d: &Document, k: &str) -> Option<f64> {
    match d.get(k)? {
        Bson::Double(f) => Some(*f),
        Bson::Int32(i) => Some(*i as f64),
        Bson::Int64(i) => Some(*i as f64),
        Bson::Decimal128(x) => x.to_string().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> CustomerOrder {
        CustomerOrder {
            id: Some("6b0b80d419bcf900065bc4a1".into()),
            customer_id: Some("57a98d98e4b00679b4a830b2".into()),
            customer: Some(Customer {
                first_name: Some("User".into()),
                last_name: Some("Name".into()),
                username: Some("user".into()),
                ..Default::default()
            }),
            address: Some(Address {
                number: Some("246".into()),
                street: Some("Whitelees Road".into()),
                city: Some("Glasgow".into()),
                postcode: Some("G67 3DL".into()),
                country: Some("United Kingdom".into()),
                ..Default::default()
            }),
            card: Some(Card {
                long_num: Some("5544154011345918".into()),
                expires: Some("08/19".into()),
                ccv: Some("958".into()),
                ..Default::default()
            }),
            items: Some(vec![Item {
                id: Some("6b0b80cc3a871a0007c32f27".into()),
                item_id: Some("3395a43e-2d88-40de-b95f-e00e1502085b".into()),
                quantity: 1,
                unit_price: 18.0,
            }]),
            shipment: Some(Shipment {
                id: Some("4aa179b2-356b-4cbd-8083-bde295ab7b9d".into()),
                name: Some("57a98d98e4b00679b4a830b2".into()),
            }),
            date: DateTime::from_timestamp_millis(1_795_915_988_173),
            total: 52.99,
        }
    }

    #[test]
    fn json_field_order_and_ids() {
        let v = sample().to_json();
        let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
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
        assert_eq!(v["customer"]["id"], Value::Null);
        assert_eq!(v["items"][0]["unitPrice"].to_string(), "18.0");
        assert_eq!(v["date"], "2026-11-29T01:33:08.173+0000");
    }

    #[test]
    fn hal_omits_ids_and_adds_links() {
        let v = sample().to_hal("http://orders");
        assert!(v.get("id").is_none());
        assert!(v["customer"].get("id").is_none());
        assert!(v["items"][0].get("id").is_none());
        assert!(v["shipment"].get("id").is_none());
        assert_eq!(
            v["_links"]["self"]["href"],
            "http://orders/orders/6b0b80d419bcf900065bc4a1"
        );
        assert_eq!(v["_links"]["order"], v["_links"]["self"]);
    }

    #[test]
    fn bson_layout_matches_spring() {
        let d = sample().to_bson();
        assert!(matches!(d.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(d.get_str("_class").unwrap(), ORDER_CLASS);
        assert_eq!(
            d.get_document("customer").unwrap().get("_id"),
            Some(&Bson::Null)
        );
        let item = d.get_array("items").unwrap()[0].as_document().unwrap();
        assert!(matches!(item.get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(item.get("quantity"), Some(Bson::Int32(1))));
        assert!(matches!(
            d.get_document("shipment").unwrap().get("_id"),
            Some(Bson::String(_))
        ));
        assert_eq!(d.get_f64("total").unwrap(), 52.99f32 as f64);
        assert_eq!(CustomerOrder::from_bson(&d), sample());
    }

    #[test]
    fn item_defaults_follow_java() {
        let i = Item::from_json(&json!({"id": "x"}));
        assert_eq!(i.item_id.as_deref(), Some(""));
        assert_eq!(i.quantity, 1);
        assert_eq!(i.unit_price, 0.0);
    }
}
