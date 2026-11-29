//! Order entities and their three representations: the downstream JSON the service consumes,
//! the Mongo document layout written by Spring Data MongoDB, and the JSON returned to clients.

use crate::jackson::float_value;
use bson::{oid::ObjectId, Bson, Document};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const COLLECTION: &str = "customerOrder";
pub const ENTITY_CLASS: &str = "works.weave.socks.orders.entities.CustomerOrder";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Address {
    pub id: Option<String>,
    pub number: Option<String>,
    pub street: Option<String>,
    pub city: Option<String>,
    pub postcode: Option<String>,
    pub country: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Card {
    pub id: Option<String>,
    pub long_num: Option<String>,
    pub expires: Option<String>,
    pub ccv: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Customer {
    #[serde(skip_deserializing)]
    pub id: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub username: Option<String>,
    #[serde(deserialize_with = "null_as_default")]
    pub addresses: Vec<Address>,
    #[serde(deserialize_with = "null_as_default")]
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    pub id: Option<String>,
    pub item_id: Option<String>,
    #[serde(deserialize_with = "null_as_default")]
    pub quantity: i32,
    #[serde(deserialize_with = "null_as_default")]
    pub unit_price: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shipment {
    pub id: Option<String>,
    pub name: Option<String>,
}

fn null_as_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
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

/// Java's `calculateTotal`: `float` accumulator, `double` item sum, plus a 4.99 shipping fee.
pub fn calculate_total(items: &[Item]) -> f32 {
    let sum: f64 = items
        .iter()
        .map(|i| (i.quantity as f32 * i.unit_price) as f64)
        .sum();
    let amount = (0f32 as f64 + sum) as f32;
    amount + 4.99f32
}

/// Jackson's default `java.util.Date` format in Spring Boot: `yyyy-MM-dd'T'HH:mm:ss.SSS+0000`.
pub fn format_date(date: &DateTime<Utc>) -> String {
    date.format("%Y-%m-%dT%H:%M:%S%.3f+0000").to_string()
}

/// Timestamp format used by the `/health` endpoint.
pub fn format_health_date(date: &DateTime<Utc>) -> String {
    date.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn opt_str(v: &Option<String>) -> Value {
    v.as_ref()
        .map(|s| Value::String(s.clone()))
        .unwrap_or(Value::Null)
}

/// Which variant of the JSON representation to render.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Plain Jackson entity serialisation (the `POST /orders` response): includes `id`s.
    Entity,
    /// Spring Data REST resource: identifiers are exposed only through `_links`.
    Resource,
}

fn put_id(map: &mut Map<String, Value>, id: &Option<String>, view: View) {
    if view == View::Entity {
        map.insert("id".into(), opt_str(id));
    }
}

impl Address {
    pub fn to_json(&self, view: View) -> Value {
        let mut m = Map::new();
        put_id(&mut m, &self.id, view);
        m.insert("number".into(), opt_str(&self.number));
        m.insert("street".into(), opt_str(&self.street));
        m.insert("city".into(), opt_str(&self.city));
        m.insert("postcode".into(), opt_str(&self.postcode));
        m.insert("country".into(), opt_str(&self.country));
        Value::Object(m)
    }
}

impl Card {
    pub fn to_json(&self, view: View) -> Value {
        let mut m = Map::new();
        put_id(&mut m, &self.id, view);
        m.insert("longNum".into(), opt_str(&self.long_num));
        m.insert("expires".into(), opt_str(&self.expires));
        m.insert("ccv".into(), opt_str(&self.ccv));
        Value::Object(m)
    }
}

impl Customer {
    pub fn to_json(&self, view: View) -> Value {
        let mut m = Map::new();
        put_id(&mut m, &self.id, view);
        m.insert("firstName".into(), opt_str(&self.first_name));
        m.insert("lastName".into(), opt_str(&self.last_name));
        m.insert("username".into(), opt_str(&self.username));
        m.insert(
            "addresses".into(),
            Value::Array(self.addresses.iter().map(|a| a.to_json(view)).collect()),
        );
        m.insert(
            "cards".into(),
            Value::Array(self.cards.iter().map(|c| c.to_json(view)).collect()),
        );
        Value::Object(m)
    }
}

impl Item {
    pub fn to_json(&self, view: View) -> Value {
        let mut m = Map::new();
        put_id(&mut m, &self.id, view);
        m.insert("itemId".into(), opt_str(&self.item_id));
        m.insert("quantity".into(), json!(self.quantity));
        m.insert("unitPrice".into(), float_value(self.unit_price));
        Value::Object(m)
    }
}

impl Shipment {
    pub fn to_json(&self, view: View) -> Value {
        let mut m = Map::new();
        put_id(&mut m, &self.id, view);
        m.insert("name".into(), opt_str(&self.name));
        Value::Object(m)
    }
}

impl CustomerOrder {
    /// Renders the order's properties in the Java field order.
    pub fn to_json(&self, view: View) -> Map<String, Value> {
        fn or_null<T>(v: &Option<T>, f: impl Fn(&T) -> Value) -> Value {
            v.as_ref().map(f).unwrap_or(Value::Null)
        }
        let mut m = Map::new();
        put_id(&mut m, &self.id, view);
        m.insert("customerId".into(), opt_str(&self.customer_id));
        m.insert(
            "customer".into(),
            or_null(&self.customer, |c| c.to_json(view)),
        );
        m.insert(
            "address".into(),
            or_null(&self.address, |a| a.to_json(view)),
        );
        m.insert("card".into(), or_null(&self.card, |c| c.to_json(view)));
        m.insert(
            "items".into(),
            or_null(&self.items, |items| {
                Value::Array(items.iter().map(|i| i.to_json(view)).collect())
            }),
        );
        m.insert(
            "shipment".into(),
            or_null(&self.shipment, |s| s.to_json(view)),
        );
        m.insert(
            "date".into(),
            or_null(&self.date, |d| Value::String(format_date(d))),
        );
        m.insert("total".into(), float_value(self.total));
        m
    }

    /// Spring Data MongoDB's mapping of `CustomerOrder` (see `_class`, `_id` conventions).
    pub fn to_document(&self) -> Document {
        let mut d = Document::new();
        if let Some(id) = &self.id {
            d.insert("_id", id_to_bson(id));
        }
        d.insert("_class", ENTITY_CLASS);
        put_str(&mut d, "customerId", &self.customer_id);
        if let Some(c) = &self.customer {
            d.insert("customer", customer_doc(c));
        }
        if let Some(a) = &self.address {
            d.insert("address", address_doc(a));
        }
        if let Some(c) = &self.card {
            d.insert("card", card_doc(c));
        }
        if let Some(items) = &self.items {
            let items: Vec<Bson> = items
                .iter()
                .map(|i| {
                    let mut d = Document::new();
                    d.insert("_id", i.id.as_deref().map(id_to_bson).unwrap_or(Bson::Null));
                    put_str(&mut d, "itemId", &i.item_id);
                    d.insert("quantity", i.quantity);
                    d.insert("unitPrice", i.unit_price as f64);
                    Bson::Document(d)
                })
                .collect();
            d.insert("items", items);
        }
        if let Some(s) = &self.shipment {
            let mut sd = Document::new();
            sd.insert("_id", s.id.as_deref().map(id_to_bson).unwrap_or(Bson::Null));
            put_str(&mut sd, "name", &s.name);
            d.insert("shipment", sd);
        }
        if let Some(date) = &self.date {
            d.insert("date", bson::DateTime::from_chrono(*date));
        }
        d.insert("total", self.total as f64);
        d
    }

    pub fn from_document(d: &Document) -> CustomerOrder {
        CustomerOrder {
            id: d.get("_id").and_then(bson_to_id),
            customer_id: get_str(d, "customerId"),
            customer: d.get_document("customer").ok().map(customer_from_doc),
            address: d.get_document("address").ok().map(address_from_doc),
            card: d.get_document("card").ok().map(card_from_doc),
            items: d.get_array("items").ok().map(|items| {
                items
                    .iter()
                    .filter_map(Bson::as_document)
                    .map(|i| Item {
                        id: i.get("_id").and_then(bson_to_id),
                        item_id: get_str(i, "itemId"),
                        quantity: crate::mongo::number(i.get("quantity")).unwrap_or(0.0) as i32,
                        unit_price: crate::mongo::number(i.get("unitPrice")).unwrap_or(0.0) as f32,
                    })
                    .collect()
            }),
            shipment: d.get_document("shipment").ok().map(|s| Shipment {
                id: s.get("_id").and_then(bson_to_id),
                name: get_str(s, "name"),
            }),
            date: match d.get("date") {
                Some(Bson::DateTime(dt)) => Some(dt.to_chrono()),
                _ => None,
            },
            total: crate::mongo::number(d.get("total")).unwrap_or(0.0) as f32,
        }
    }
}

/// Spring stores `String` ids that look like ObjectIds as real ObjectIds.
pub fn id_to_bson(id: &str) -> Bson {
    match ObjectId::parse_str(id) {
        Ok(oid) if id.len() == 24 => Bson::ObjectId(oid),
        _ => Bson::String(id.to_string()),
    }
}

fn bson_to_id(b: &Bson) -> Option<String> {
    match b {
        Bson::ObjectId(oid) => Some(oid.to_hex()),
        Bson::String(s) => Some(s.clone()),
        Bson::Null => None,
        other => Some(other.to_string()),
    }
}

fn put_str(d: &mut Document, key: &str, v: &Option<String>) {
    if let Some(v) = v {
        d.insert(key, v.as_str());
    }
}

fn get_str(d: &Document, key: &str) -> Option<String> {
    match d.get(key) {
        Some(Bson::String(s)) => Some(s.clone()),
        Some(Bson::Null) | None => None,
        Some(other) => Some(other.to_string()),
    }
}

fn nested_id(id: &Option<String>) -> Bson {
    id.as_deref().map(id_to_bson).unwrap_or(Bson::Null)
}

fn address_doc(a: &Address) -> Document {
    let mut d = Document::new();
    d.insert("_id", nested_id(&a.id));
    put_str(&mut d, "number", &a.number);
    put_str(&mut d, "street", &a.street);
    put_str(&mut d, "city", &a.city);
    put_str(&mut d, "postcode", &a.postcode);
    put_str(&mut d, "country", &a.country);
    d
}

fn card_doc(c: &Card) -> Document {
    let mut d = Document::new();
    d.insert("_id", nested_id(&c.id));
    put_str(&mut d, "longNum", &c.long_num);
    put_str(&mut d, "expires", &c.expires);
    put_str(&mut d, "ccv", &c.ccv);
    d
}

fn customer_doc(c: &Customer) -> Document {
    let mut d = Document::new();
    d.insert("_id", nested_id(&c.id));
    put_str(&mut d, "firstName", &c.first_name);
    put_str(&mut d, "lastName", &c.last_name);
    put_str(&mut d, "username", &c.username);
    d.insert(
        "addresses",
        c.addresses
            .iter()
            .map(|a| Bson::Document(address_doc(a)))
            .collect::<Vec<_>>(),
    );
    d.insert(
        "cards",
        c.cards
            .iter()
            .map(|c| Bson::Document(card_doc(c)))
            .collect::<Vec<_>>(),
    );
    d
}

fn address_from_doc(d: &Document) -> Address {
    Address {
        id: d.get("_id").and_then(bson_to_id),
        number: get_str(d, "number"),
        street: get_str(d, "street"),
        city: get_str(d, "city"),
        postcode: get_str(d, "postcode"),
        country: get_str(d, "country"),
    }
}

fn card_from_doc(d: &Document) -> Card {
    Card {
        id: d.get("_id").and_then(bson_to_id),
        long_num: get_str(d, "longNum"),
        expires: get_str(d, "expires"),
        ccv: get_str(d, "ccv"),
    }
}

fn customer_from_doc(d: &Document) -> Customer {
    let docs = |key: &str| -> Vec<Document> {
        d.get_array(key)
            .map(|a| a.iter().filter_map(Bson::as_document).cloned().collect())
            .unwrap_or_default()
    };
    Customer {
        id: d.get("_id").and_then(bson_to_id),
        first_name: get_str(d, "firstName"),
        last_name: get_str(d, "lastName"),
        username: get_str(d, "username"),
        addresses: docs("addresses").iter().map(address_from_doc).collect(),
        cards: docs("cards").iter().map(card_from_doc).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_customer_addresses_and_cards_keep_their_ids() {
        let customer: Customer = serde_json::from_value(json!({
            "id": "c1",
            "addresses": [{"id": "a1", "street": "Main"}],
            "cards": [{"id": "k1", "longNum": "1234"}],
        }))
        .unwrap();
        assert_eq!(customer.id, None);
        assert_eq!(customer.addresses[0].id.as_deref(), Some("a1"));
        assert_eq!(customer.cards[0].id.as_deref(), Some("k1"));
    }
    use chrono::TimeZone;

    fn sample() -> CustomerOrder {
        CustomerOrder {
            id: Some("6b0b7348e9e836000625f3bb".into()),
            customer_id: Some("57a98d98e4b00679b4a830af".into()),
            customer: Some(Customer {
                first_name: Some("Eve".into()),
                last_name: Some("Berger".into()),
                username: Some("Eve_Berger".into()),
                ..Default::default()
            }),
            address: Some(Address {
                number: Some("246".into()),
                ..Default::default()
            }),
            card: Some(Card {
                long_num: Some("5953580604169678".into()),
                ..Default::default()
            }),
            items: Some(vec![Item {
                id: Some("6b0b731d8c42240007cfb1c9".into()),
                item_id: Some("837ab141-399e-4c1f-9abc-bace40296bac".into()),
                quantity: 1,
                unit_price: 15.0,
            }]),
            shipment: Some(Shipment {
                id: Some("8d75ab7c-cdab-467e-be58-55c511271e7a".into()),
                name: Some("57a98d98e4b00679b4a830af".into()),
            }),
            date: Some(Utc.with_ymd_and_hms(2026, 11, 29, 0, 35, 20).unwrap()),
            total: calculate_total(&[Item {
                quantity: 1,
                unit_price: 15.0,
                ..Default::default()
            }]),
        }
    }

    #[test]
    fn total_matches_java_float_arithmetic() {
        assert_eq!(calculate_total(&[]) as f64, 4.989999771118164);
        let items = [Item {
            quantity: 1,
            unit_price: 15.0,
            ..Default::default()
        }];
        assert_eq!(calculate_total(&items) as f64, 19.989999771118164);
        let items = [
            Item {
                quantity: 2,
                unit_price: 12.0,
                ..Default::default()
            },
            Item {
                quantity: 1,
                unit_price: 9.0,
                ..Default::default()
            },
        ];
        assert_eq!(
            float_value(calculate_total(&items)).to_string(),
            "37.989998"
        );
    }

    #[test]
    fn mongo_document_round_trips_in_spring_layout() {
        let order = sample();
        let doc = order.to_document();
        assert_eq!(doc.get_str("_class").unwrap(), ENTITY_CLASS);
        assert!(matches!(doc.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(
            doc.get_document("customer").unwrap().get("_id"),
            Some(&Bson::Null)
        );
        let item = doc.get_array("items").unwrap()[0]
            .as_document()
            .unwrap()
            .clone();
        assert!(matches!(item.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(item.get("quantity"), Some(&Bson::Int32(1)));
        let shipment = doc.get_document("shipment").unwrap();
        assert!(matches!(shipment.get("_id"), Some(Bson::String(_))));
        assert_eq!(doc.get_f64("total").unwrap(), 19.989999771118164);
        assert_eq!(CustomerOrder::from_document(&doc), order);
    }

    #[test]
    fn resource_view_hides_ids_and_entity_view_shows_them() {
        let order = sample();
        let resource = Value::Object(order.to_json(View::Resource));
        assert!(resource.get("id").is_none());
        assert!(resource["items"][0].get("id").is_none());
        assert_eq!(resource["date"], "2026-11-29T00:35:20.000+0000");
        assert_eq!(resource["total"].to_string(), "19.99");
        let entity = Value::Object(order.to_json(View::Entity));
        assert_eq!(entity["id"], "6b0b7348e9e836000625f3bb");
        assert_eq!(entity["customer"]["id"], Value::Null);
        assert_eq!(
            entity["shipment"]["id"],
            "8d75ab7c-cdab-467e-be58-55c511271e7a"
        );
    }

    #[test]
    fn deserialises_downstream_payloads() {
        let item: Item = serde_json::from_value(json!({
            "id": "abc", "itemId": "x", "quantity": 2, "unitPrice": 7.5, "extra": true
        }))
        .unwrap();
        assert_eq!(item.quantity, 2);
        assert_eq!(item.unit_price, 7.5);
        let customer: Customer = serde_json::from_value(json!({
            "firstName": "User", "lastName": "Name", "username": "user", "id": "ignored",
            "_links": {"self": {"href": "http://user/customers/1"}}
        }))
        .unwrap();
        assert_eq!(customer.id, None);
        assert!(customer.addresses.is_empty());
    }
}
