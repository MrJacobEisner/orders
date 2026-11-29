//! Domain entities, their MongoDB document layout (as written by Spring Data
//! MongoDB) and their JSON representations (as written by Jackson / Spring
//! Data REST).

use bson::{oid::ObjectId, Bson, Document};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use serde_json::Value;

/// `_class` discriminator Spring Data MongoDB stores on every order document.
pub const ORDER_CLASS: &str = "works.weave.socks.orders.entities.CustomerOrder";
pub const SHIPPING_COST: f32 = 4.99;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Address {
    pub id: Option<String>,
    pub number: Option<String>,
    pub street: Option<String>,
    pub city: Option<String>,
    pub postcode: Option<String>,
    pub country: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Card {
    pub id: Option<String>,
    pub long_num: Option<String>,
    pub expires: Option<String>,
    pub ccv: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Customer {
    pub id: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub username: Option<String>,
    pub addresses: Vec<Address>,
    pub cards: Vec<Card>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: Option<String>,
    pub item_id: Option<String>,
    pub quantity: i32,
    pub unit_price: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shipment {
    pub id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomerOrder {
    pub id: Option<String>,
    pub customer_id: Option<String>,
    pub customer: Option<Customer>,
    pub address: Option<Address>,
    pub card: Option<Card>,
    pub items: Option<Vec<Item>>,
    pub shipment: Option<Shipment>,
    /// Milliseconds since the Unix epoch.
    pub date: Option<i64>,
    pub total: f32,
}

impl Shipment {
    /// Equivalent of `new Shipment(name)`: random UUID id.
    pub fn new(name: impl Into<String>) -> Self {
        Shipment {
            id: Some(uuid::Uuid::new_v4().to_string()),
            name: Some(name.into()),
        }
    }
}

/// Order total exactly as the Java service computes it: `int * float`
/// products widened to double, summed with `DoubleStream.sum()` (Kahan
/// summation with the JDK <= 17 final step), narrowed to float, then the
/// shipping cost added in float arithmetic.
pub fn calculate_total(items: &[Item]) -> f32 {
    let mut sum = 0f64;
    let mut compensation = 0f64;
    let mut simple = 0f64;
    for item in items {
        let value = (item.quantity as f32 * item.unit_price) as f64;
        let tmp = value - compensation;
        let velvel = sum + tmp;
        compensation = (velvel - sum) - tmp;
        sum = velvel;
        simple += value;
    }
    let mut total = sum + compensation;
    if total.is_nan() && simple.is_infinite() {
        total = simple;
    }
    let mut amount = 0f32;
    amount = (amount as f64 + total) as f32;
    amount += SHIPPING_COST;
    amount
}

/// Java `[\w-]+$` applied to the customer's self link.
pub fn parse_id(href: &str) -> Option<String> {
    let start = href
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .last()
        .map(|(i, _)| i)?;
    Some(href[start..].to_string())
}

// ---------------------------------------------------------------------------
// Downstream JSON (lenient, like Jackson with FAIL_ON_UNKNOWN_PROPERTIES=false)

fn jstr(v: &Value, k: &str) -> Option<String> {
    match v.get(k)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn jnum(v: &Value, k: &str) -> Option<f64> {
    match v.get(k)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

impl Address {
    /// HAL resource content. The id is never taken over: Spring HATEOAS'
    /// `Resource<Address>` leaves it null, so stored orders carry `_id: null`.
    pub fn from_json(v: &Value) -> Self {
        Address {
            id: None,
            number: jstr(v, "number"),
            street: jstr(v, "street"),
            city: jstr(v, "city"),
            postcode: jstr(v, "postcode"),
            country: jstr(v, "country"),
        }
    }
}

impl Card {
    pub fn from_json(v: &Value) -> Self {
        Card {
            id: None,
            long_num: jstr(v, "longNum"),
            expires: jstr(v, "expires"),
            ccv: jstr(v, "ccv"),
        }
    }
}

impl Customer {
    pub fn from_json(v: &Value) -> Self {
        let list = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        Customer {
            id: None,
            first_name: jstr(v, "firstName"),
            last_name: jstr(v, "lastName"),
            username: jstr(v, "username"),
            addresses: list("addresses").iter().map(Address::from_json).collect(),
            cards: list("cards").iter().map(Card::from_json).collect(),
        }
    }
}

impl Item {
    /// Missing fields take the Java no-arg constructor defaults
    /// (`itemId = ""`, `quantity = 1`, `unitPrice = 0`).
    pub fn from_json(v: &Value) -> Self {
        Item {
            id: jstr(v, "id"),
            item_id: Some(jstr(v, "itemId").unwrap_or_default()),
            quantity: jnum(v, "quantity").map(|q| q as i32).unwrap_or(1),
            unit_price: jnum(v, "unitPrice").map(|p| p as f32).unwrap_or(0.0),
        }
    }
}

impl Shipment {
    pub fn from_json(v: &Value) -> Self {
        let defaults = Shipment::new("");
        Shipment {
            id: if v.get("id").is_some() { jstr(v, "id") } else { defaults.id },
            name: if v.get("name").is_some() { jstr(v, "name") } else { defaults.name },
        }
    }
}

// ---------------------------------------------------------------------------
// MongoDB documents (Spring Data MongoDB mapping)

/// Spring Data converts String ids that are valid ObjectIds to ObjectId.
pub fn id_to_bson(id: Option<&str>) -> Bson {
    match id {
        None => Bson::Null,
        Some(s) if s.len() == 24 => match ObjectId::parse_str(s) {
            Ok(oid) => Bson::ObjectId(oid),
            Err(_) => Bson::String(s.to_string()),
        },
        Some(s) => Bson::String(s.to_string()),
    }
}

fn bson_to_string(b: &Bson) -> Option<String> {
    match b {
        Bson::String(s) => Some(s.clone()),
        Bson::ObjectId(o) => Some(o.to_hex()),
        Bson::Int32(i) => Some(i.to_string()),
        Bson::Int64(i) => Some(i.to_string()),
        Bson::Double(d) => Some(d.to_string()),
        Bson::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

fn bstr(d: &Document, k: &str) -> Option<String> {
    d.get(k).and_then(bson_to_string)
}

fn bnum(d: &Document, k: &str) -> Option<f64> {
    match d.get(k)? {
        Bson::Double(v) => Some(*v),
        Bson::Int32(v) => Some(*v as f64),
        Bson::Int64(v) => Some(*v as f64),
        Bson::Decimal128(v) => v.to_string().parse().ok(),
        _ => None,
    }
}

fn bdoc<'a>(d: &'a Document, k: &str) -> Option<&'a Document> {
    match d.get(k)? {
        Bson::Document(doc) => Some(doc),
        _ => None,
    }
}

fn bdocs<'a>(d: &'a Document, k: &str) -> Option<Vec<&'a Document>> {
    match d.get(k)? {
        Bson::Array(a) => Some(
            a.iter()
                .filter_map(|b| match b {
                    // Lazy @DBRef entries ({$ref, $id}) cannot be resolved here.
                    Bson::Document(doc) if !doc.contains_key("$ref") => Some(doc),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

fn put_str(d: &mut Document, k: &str, v: &Option<String>) {
    if let Some(v) = v {
        d.insert(k, v.as_str());
    }
}

impl Address {
    pub fn to_document(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(self.id.as_deref()));
        put_str(&mut d, "number", &self.number);
        put_str(&mut d, "street", &self.street);
        put_str(&mut d, "city", &self.city);
        put_str(&mut d, "postcode", &self.postcode);
        put_str(&mut d, "country", &self.country);
        d
    }

    pub fn from_document(d: &Document) -> Self {
        Address {
            id: bstr(d, "_id"),
            number: bstr(d, "number"),
            street: bstr(d, "street"),
            city: bstr(d, "city"),
            postcode: bstr(d, "postcode"),
            country: bstr(d, "country"),
        }
    }
}

impl Card {
    pub fn to_document(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(self.id.as_deref()));
        put_str(&mut d, "longNum", &self.long_num);
        put_str(&mut d, "expires", &self.expires);
        put_str(&mut d, "ccv", &self.ccv);
        d
    }

    pub fn from_document(d: &Document) -> Self {
        Card {
            id: bstr(d, "_id"),
            long_num: bstr(d, "longNum"),
            expires: bstr(d, "expires"),
            ccv: bstr(d, "ccv"),
        }
    }
}

impl Customer {
    pub fn to_document(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(self.id.as_deref()));
        put_str(&mut d, "firstName", &self.first_name);
        put_str(&mut d, "lastName", &self.last_name);
        put_str(&mut d, "username", &self.username);
        d.insert(
            "addresses",
            self.addresses
                .iter()
                .map(|a| Bson::Document(a.to_document()))
                .collect::<Vec<_>>(),
        );
        d.insert(
            "cards",
            self.cards
                .iter()
                .map(|c| Bson::Document(c.to_document()))
                .collect::<Vec<_>>(),
        );
        d
    }

    pub fn from_document(d: &Document) -> Self {
        Customer {
            id: bstr(d, "_id"),
            first_name: bstr(d, "firstName"),
            last_name: bstr(d, "lastName"),
            username: bstr(d, "username"),
            addresses: bdocs(d, "addresses")
                .unwrap_or_default()
                .into_iter()
                .map(Address::from_document)
                .collect(),
            cards: bdocs(d, "cards")
                .unwrap_or_default()
                .into_iter()
                .map(Card::from_document)
                .collect(),
        }
    }
}

impl Item {
    pub fn to_document(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(self.id.as_deref()));
        put_str(&mut d, "itemId", &self.item_id);
        d.insert("quantity", self.quantity);
        d.insert("unitPrice", self.unit_price as f64);
        d
    }

    pub fn from_document(d: &Document) -> Self {
        Item {
            id: bstr(d, "_id"),
            item_id: bstr(d, "itemId"),
            quantity: bnum(d, "quantity").map(|q| q as i32).unwrap_or(0),
            unit_price: bnum(d, "unitPrice").map(|p| p as f32).unwrap_or(0.0),
        }
    }
}

impl Shipment {
    pub fn to_document(&self) -> Document {
        let mut d = Document::new();
        d.insert("_id", id_to_bson(self.id.as_deref()));
        put_str(&mut d, "name", &self.name);
        d
    }

    pub fn from_document(d: &Document) -> Self {
        Shipment {
            id: bstr(d, "_id"),
            name: bstr(d, "name"),
        }
    }
}

impl CustomerOrder {
    /// Document layout written by Spring Data MongoDB for `CustomerOrder`.
    pub fn to_document(&self) -> Document {
        let mut d = Document::new();
        let id = match self.id.as_deref() {
            Some(id) => id_to_bson(Some(id)),
            None => Bson::ObjectId(ObjectId::new()),
        };
        d.insert("_id", id);
        d.insert("_class", ORDER_CLASS);
        put_str(&mut d, "customerId", &self.customer_id);
        if let Some(c) = &self.customer {
            d.insert("customer", c.to_document());
        }
        if let Some(a) = &self.address {
            d.insert("address", a.to_document());
        }
        if let Some(c) = &self.card {
            d.insert("card", c.to_document());
        }
        if let Some(items) = &self.items {
            d.insert(
                "items",
                items
                    .iter()
                    .map(|i| Bson::Document(i.to_document()))
                    .collect::<Vec<_>>(),
            );
        }
        if let Some(s) = &self.shipment {
            d.insert("shipment", s.to_document());
        }
        if let Some(ms) = self.date {
            d.insert("date", bson::DateTime::from_millis(ms));
        }
        d.insert("total", self.total as f64);
        d
    }

    pub fn from_document(d: &Document) -> Self {
        CustomerOrder {
            id: bstr(d, "_id"),
            customer_id: bstr(d, "customerId"),
            customer: bdoc(d, "customer").map(Customer::from_document),
            address: bdoc(d, "address").map(Address::from_document),
            card: bdoc(d, "card").map(Card::from_document),
            items: bdocs(d, "items").map(|v| v.into_iter().map(Item::from_document).collect()),
            shipment: bdoc(d, "shipment").map(Shipment::from_document),
            date: match d.get("date") {
                Some(Bson::DateTime(dt)) => Some(dt.timestamp_millis()),
                Some(Bson::Int64(ms)) => Some(*ms),
                _ => None,
            },
            total: bnum(d, "total").map(|t| t as f32).unwrap_or(0.0),
        }
    }
}

// ---------------------------------------------------------------------------
// JSON output (Jackson field order; Spring Data REST hides `id` properties)

/// Jackson's default `java.util.Date` format in Spring Boot 1.4 (UTC).
pub fn format_date(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3f+0000").to_string())
}

trait Fields {
    fn write<M: SerializeMap>(&self, m: &mut M, ids: bool) -> Result<(), M::Error>;
}

/// JSON view of an entity; `ids` controls whether `id` properties are
/// emitted (plain Jackson) or hidden (Spring Data REST HAL output).
pub struct Json<'a, T>(pub &'a T, pub bool);

impl<T: Fields> Serialize for Json<'_, T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        self.0.write(&mut m, self.1)?;
        m.end()
    }
}

struct JsonList<'a, T>(&'a [T], bool);

impl<T: Fields> Serialize for JsonList<'_, T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.0.len()))?;
        for v in self.0 {
            seq.serialize_element(&Json(v, self.1))?;
        }
        seq.end()
    }
}

impl Fields for Address {
    fn write<M: SerializeMap>(&self, m: &mut M, ids: bool) -> Result<(), M::Error> {
        if ids {
            m.serialize_entry("id", &self.id)?;
        }
        m.serialize_entry("number", &self.number)?;
        m.serialize_entry("street", &self.street)?;
        m.serialize_entry("city", &self.city)?;
        m.serialize_entry("postcode", &self.postcode)?;
        m.serialize_entry("country", &self.country)
    }
}

impl Fields for Card {
    fn write<M: SerializeMap>(&self, m: &mut M, ids: bool) -> Result<(), M::Error> {
        if ids {
            m.serialize_entry("id", &self.id)?;
        }
        m.serialize_entry("longNum", &self.long_num)?;
        m.serialize_entry("expires", &self.expires)?;
        m.serialize_entry("ccv", &self.ccv)
    }
}

impl Fields for Customer {
    fn write<M: SerializeMap>(&self, m: &mut M, ids: bool) -> Result<(), M::Error> {
        if ids {
            m.serialize_entry("id", &self.id)?;
        }
        m.serialize_entry("firstName", &self.first_name)?;
        m.serialize_entry("lastName", &self.last_name)?;
        m.serialize_entry("username", &self.username)?;
        m.serialize_entry("addresses", &JsonList(&self.addresses, ids))?;
        m.serialize_entry("cards", &JsonList(&self.cards, ids))
    }
}

impl Fields for Item {
    fn write<M: SerializeMap>(&self, m: &mut M, ids: bool) -> Result<(), M::Error> {
        if ids {
            m.serialize_entry("id", &self.id)?;
        }
        m.serialize_entry("itemId", &self.item_id)?;
        m.serialize_entry("quantity", &self.quantity)?;
        m.serialize_entry("unitPrice", &self.unit_price)
    }
}

impl Fields for Shipment {
    fn write<M: SerializeMap>(&self, m: &mut M, ids: bool) -> Result<(), M::Error> {
        if ids {
            m.serialize_entry("id", &self.id)?;
        }
        m.serialize_entry("name", &self.name)
    }
}

/// `CustomerOrder` as JSON. Without links it is the plain Jackson form
/// returned by `POST /orders`; with a self link it is the Spring Data REST
/// HAL entity form (`id`s hidden, `_links.self` / `_links.order`).
pub struct OrderJson<'a> {
    pub order: &'a CustomerOrder,
    pub self_href: Option<String>,
}

impl<'a> OrderJson<'a> {
    pub fn plain(order: &'a CustomerOrder) -> Self {
        OrderJson { order, self_href: None }
    }

    pub fn hal(order: &'a CustomerOrder, base: &str) -> Self {
        let id = order.id.as_deref().unwrap_or_default();
        OrderJson {
            order,
            self_href: Some(format!("{base}/orders/{id}")),
        }
    }
}

impl Serialize for OrderJson<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let o = self.order;
        let ids = self.self_href.is_none();
        let mut m = s.serialize_map(None)?;
        if ids {
            m.serialize_entry("id", &o.id)?;
        }
        m.serialize_entry("customerId", &o.customer_id)?;
        m.serialize_entry("customer", &o.customer.as_ref().map(|c| Json(c, ids)))?;
        m.serialize_entry("address", &o.address.as_ref().map(|a| Json(a, ids)))?;
        m.serialize_entry("card", &o.card.as_ref().map(|c| Json(c, ids)))?;
        m.serialize_entry("items", &o.items.as_deref().map(|i| JsonList(i, ids)))?;
        m.serialize_entry("shipment", &o.shipment.as_ref().map(|sh| Json(sh, ids)))?;
        m.serialize_entry("date", &o.date.and_then(format_date))?;
        m.serialize_entry("total", &o.total)?;
        if let Some(href) = &self.self_href {
            m.serialize_entry(
                "_links",
                &Links(vec![
                    Link::new("self", href.clone()),
                    Link::new("order", href.clone()),
                ]),
            )?;
        }
        m.end()
    }
}

pub struct Link {
    pub rel: &'static str,
    pub href: String,
    pub templated: bool,
}

impl Link {
    pub fn new(rel: &'static str, href: String) -> Self {
        Link { rel, href, templated: false }
    }

    pub fn templated(rel: &'static str, href: String) -> Self {
        Link { rel, href, templated: true }
    }
}

pub struct Links(pub Vec<Link>);

impl Serialize for Links {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        struct One<'a>(&'a Link);
        impl Serialize for One<'_> {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let mut m = s.serialize_map(None)?;
                m.serialize_entry("href", &self.0.href)?;
                if self.0.templated {
                    m.serialize_entry("templated", &true)?;
                }
                m.end()
            }
        }
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for l in &self.0 {
            m.serialize_entry(l.rel, &One(l))?;
        }
        m.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(q: i32, p: f32) -> Item {
        Item { id: None, item_id: Some("x".into()), quantity: q, unit_price: p }
    }

    #[test]
    fn totals_match_java_float_arithmetic() {
        // Values observed from the Java service.
        assert_eq!(calculate_total(&[item(1, 18.0)]).to_string(), "22.99");
        assert_eq!(calculate_total(&[item(1, 18.0), item(1, 15.0)]).to_string(), "37.989998");
        assert_eq!(
            calculate_total(&[item(1, 18.0), item(1, 15.0), item(1, 17.32)]).to_string(),
            "55.309998"
        );
        assert_eq!(calculate_total(&[item(1, 18.0), item(1, 17.32)]).to_string(), "40.309998");
        assert_eq!(calculate_total(&[]).to_string(), "4.99");
    }

    #[test]
    fn parses_customer_id_like_java_regex() {
        assert_eq!(
            parse_id("http://user/customers/57a98d98e4b00679b4a830b2").as_deref(),
            Some("57a98d98e4b00679b4a830b2")
        );
        assert_eq!(parse_id("http://x/a-b_c").as_deref(), Some("a-b_c"));
        assert_eq!(parse_id("http://x/"), None);
    }

    #[test]
    fn document_layout_matches_spring_data() {
        let order = CustomerOrder {
            id: Some("6b0b7425166c11000708ebb9".into()),
            customer_id: Some("57a98d98e4b00679b4a830b2".into()),
            customer: Some(Customer {
                first_name: Some("User".into()),
                ..Default::default()
            }),
            address: Some(Address { number: Some("246".into()), ..Default::default() }),
            card: Some(Card { long_num: Some("5544".into()), ..Default::default() }),
            items: Some(vec![Item {
                id: Some("6b0b74257e3e3c0007a5f389".into()),
                item_id: Some("3395a43e".into()),
                quantity: 1,
                unit_price: 18.0,
            }]),
            shipment: Some(Shipment {
                id: Some("9368b5cc-9b02-4e61-bd23-5020ce307b33".into()),
                name: Some("57a98d98e4b00679b4a830b2".into()),
            }),
            date: Some(1_795_912_741_952),
            total: 22.99,
        };
        let d = order.to_document();
        let keys: Vec<&str> = d.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["_id", "_class", "customerId", "customer", "address", "card", "items", "shipment", "date", "total"]
        );
        assert!(matches!(d.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(d.get_str("_class").unwrap(), ORDER_CLASS);
        assert_eq!(d.get_document("customer").unwrap().get("_id"), Some(&Bson::Null));
        let item = d.get_array("items").unwrap()[0].as_document().unwrap().clone();
        assert!(matches!(item.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(item.get("quantity"), Some(&Bson::Int32(1)));
        assert_eq!(item.get("unitPrice"), Some(&Bson::Double(18.0)));
        assert!(matches!(d.get_document("shipment").unwrap().get("_id"), Some(Bson::String(_))));
        assert_eq!(d.get("total"), Some(&Bson::Double(22.99f32 as f64)));
        assert!(matches!(d.get("date"), Some(Bson::DateTime(_))));
        assert_eq!(CustomerOrder::from_document(&d), order);
    }

    #[test]
    fn plain_and_hal_json() {
        let order = CustomerOrder {
            id: Some("abc".into()),
            items: Some(vec![item(2, 1.5)]),
            date: Some(1_795_912_741_952),
            total: 7.99,
            ..Default::default()
        };
        let plain = serde_json::to_value(OrderJson::plain(&order)).unwrap();
        assert_eq!(plain["id"], json!("abc"));
        assert_eq!(plain["items"][0]["id"], Value::Null);
        assert_eq!(plain["date"], json!("2026-11-29T00:39:01.952+0000"));
        assert_eq!(plain["customer"], Value::Null);
        let hal = serde_json::to_value(OrderJson::hal(&order, "http://orders")).unwrap();
        assert!(hal.get("id").is_none());
        assert!(hal["items"][0].get("id").is_none());
        assert_eq!(hal["_links"]["self"]["href"], json!("http://orders/orders/abc"));
        assert_eq!(hal["_links"]["order"]["href"], json!("http://orders/orders/abc"));
    }

    #[test]
    fn downstream_json_is_lenient() {
        let i = Item::from_json(&json!({"id": "1", "quantity": 2.0, "unitPrice": "3.5", "extra": 1}));
        assert_eq!((i.quantity, i.unit_price, i.item_id.as_deref()), (2, 3.5, Some("")));
        let c = Customer::from_json(&json!({"firstName": "A", "id": "x", "_links": {}}));
        assert_eq!(c.id, None);
        assert!(c.addresses.is_empty());
        let s = Shipment::from_json(&json!({"name": "n"}));
        assert_eq!(s.name.as_deref(), Some("n"));
        assert_eq!(s.id.unwrap().len(), 36);
    }
}
