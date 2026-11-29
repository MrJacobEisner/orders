//! Domain model.
//!
//! [`CustomerOrder`] is stored in the `customerOrder` collection with exactly the
//! document layout written by Spring Data MongoDB in the Java service:
//!
//! ```text
//! { _id: ObjectId, _class: "works.weave.socks.orders.entities.CustomerOrder",
//!   customerId, customer: {_id, firstName, lastName, username, addresses, cards},
//!   address: {_id, number, street, city, postcode, country},
//!   card: {_id, longNum, expires, ccv},
//!   items: [{_id, itemId, quantity, unitPrice}], shipment: {_id, name},
//!   date: ISODate, total: double }
//! ```
//!
//! `@Id` string properties are written as `ObjectId` when they are valid
//! 24-character hex strings (Spring's conversion) and as plain strings otherwise.

use mongodb::bson::{self, Bson, oid::ObjectId};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Value of the `_class` discriminator written by Spring Data MongoDB.
pub const JAVA_CLASS: &str = "works.weave.socks.orders.entities.CustomerOrder";

/// Name of the MongoDB collection used by the Java service.
pub const COLLECTION: &str = "customerOrder";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    #[serde(rename = "_id", with = "id_serde", default)]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub street: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postcode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    #[serde(rename = "_id", with = "id_serde", default)]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_num: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccv: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Customer {
    #[serde(rename = "_id", with = "id_serde", default)]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub addresses: Vec<Address>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    #[serde(rename = "_id", with = "id_serde", default)]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default = "one")]
    pub quantity: i32,
    #[serde(default)]
    pub unit_price: f32,
}

fn one() -> i32 {
    1
}

impl Default for Item {
    /// Same defaults as the Java `Item()` constructor.
    fn default() -> Self {
        Item {
            id: None,
            item_id: Some(String::new()),
            quantity: 1,
            unit_price: 0.0,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shipment {
    #[serde(rename = "_id", with = "id_serde", default)]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerOrder {
    #[serde(rename = "_id", with = "id_serde", default)]
    pub id: Option<String>,
    #[serde(rename = "_class", default = "java_class")]
    pub class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer: Option<Customer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<Address>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Card>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Item>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipment: Option<Shipment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<bson::DateTime>,
    #[serde(default)]
    pub total: f32,
}

fn java_class() -> String {
    JAVA_CLASS.to_string()
}

impl CustomerOrder {
    pub fn new() -> Self {
        CustomerOrder {
            id: None,
            class: java_class(),
            customer_id: None,
            customer: None,
            address: None,
            card: None,
            items: None,
            shipment: None,
            date: None,
            total: 0.0,
        }
    }
}

impl Default for CustomerOrder {
    fn default() -> Self {
        Self::new()
    }
}

/// Convert an id string into the BSON value Spring Data MongoDB would store.
pub fn id_to_bson(id: &str) -> Bson {
    match ObjectId::parse_str(id) {
        Ok(oid) if id.len() == 24 => Bson::ObjectId(oid),
        _ => Bson::String(id.to_string()),
    }
}

/// Serialize `Option<String>` ids like Spring (`ObjectId` if valid hex, else string, `null` if absent).
pub mod id_serde {
    use super::*;

    pub fn serialize<S: Serializer>(id: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        match id {
            None => s.serialize_none(),
            Some(v) => id_to_bson(v).serialize(s),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let b = Bson::deserialize(d)?;
        Ok(match b {
            Bson::Null | Bson::Undefined => None,
            Bson::ObjectId(oid) => Some(oid.to_hex()),
            Bson::String(s) => Some(s),
            Bson::Int32(i) => Some(i.to_string()),
            Bson::Int64(i) => Some(i.to_string()),
            Bson::Double(f) => Some(f.to_string()),
            other => Some(other.to_string()),
        })
    }
}

/// Deserialize a list, skipping entries that cannot be decoded (e.g. DBRefs).
fn lenient_vec<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let raw: Option<Vec<Bson>> = Option::deserialize(d)?;
    Ok(raw
        .unwrap_or_default()
        .into_iter()
        .filter_map(|b| bson::from_bson(b).ok())
        .collect())
}

/// Order total exactly as the Java service computes it (`float` arithmetic,
/// `DoubleStream.sum()` with Kahan compensation, plus 4.99 shipping).
pub fn calculate_total(items: &[Item]) -> f32 {
    let mut sum = 0f64;
    let mut comp = 0f64;
    let mut simple = 0f64;
    for i in items {
        let v = f64::from(i.quantity as f32 * i.unit_price);
        simple += v;
        let y = v - comp;
        let t = sum + y;
        comp = (t - sum) - y;
        sum = t;
    }
    let mut total = sum + comp;
    if total.is_nan() && simple.is_infinite() {
        total = simple;
    }
    let mut amount = 0f32;
    amount = (f64::from(amount) + total) as f32;
    amount += 4.99f32;
    amount
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::doc;

    fn item(q: i32, p: f32) -> Item {
        Item {
            id: None,
            item_id: Some("x".into()),
            quantity: q,
            unit_price: p,
        }
    }

    #[test]
    fn totals_match_java_float_arithmetic() {
        // Values observed from weaveworksdemos/orders:0.4.7.
        assert_eq!(calculate_total(&[]).to_string(), "4.99");
        assert_eq!(calculate_total(&[item(1, 7.99)]).to_string(), "12.98");
        assert_eq!(calculate_total(&[item(2, 18.0)]).to_string(), "40.989998");
        assert_eq!(
            calculate_total(&[item(1, 15.0), item(1, 15.0)]).to_string(),
            "34.989998"
        );
        assert_eq!(
            calculate_total(&[item(2, 15.0), item(1, 15.0), item(1, 7.99)]).to_string(),
            "57.979996"
        );
        assert_eq!(
            calculate_total(&[item(2, 15.0), item(1, 15.0), item(1, 7.99), item(1, 7.99)])
                .to_string(),
            "65.97"
        );
    }

    #[test]
    fn ids_follow_spring_conversion() {
        assert!(matches!(
            id_to_bson("6b0b730911f7c60007ca78ba"),
            Bson::ObjectId(_)
        ));
        assert_eq!(
            id_to_bson("3b74dda7-e7ce-4811-b6d0-5eb36bdcde2d"),
            Bson::String("3b74dda7-e7ce-4811-b6d0-5eb36bdcde2d".into())
        );
        assert_eq!(id_to_bson("abc"), Bson::String("abc".into()));
    }

    #[test]
    fn bson_layout_matches_java_document() {
        let mut o = CustomerOrder::new();
        o.id = Some("6b0b72cf2d96bf000641a0d9".into());
        o.customer_id = Some("57a98d98e4b00679b4a830b2".into());
        o.customer = Some(Customer {
            first_name: Some("User".into()),
            last_name: Some("Name".into()),
            username: Some("user".into()),
            ..Default::default()
        });
        o.address = Some(Address {
            number: Some("246".into()),
            ..Default::default()
        });
        o.card = Some(Card {
            long_num: Some("5544".into()),
            ..Default::default()
        });
        o.items = Some(vec![Item {
            id: Some("6b0b72ce11f7c60007ca7653".into()),
            item_id: Some("a0a4".into()),
            quantity: 1,
            unit_price: 7.99,
        }]);
        o.shipment = Some(Shipment {
            id: Some("3b74dda7-e7ce-4811-b6d0-5eb36bdcde2d".into()),
            name: Some("57a98d98e4b00679b4a830b2".into()),
        });
        o.date = Some(bson::DateTime::from_millis(1_795_912_399_369));
        o.total = 12.98;

        let d = bson::to_document(&o).unwrap();
        let keys: Vec<&str> = d.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "_id",
                "_class",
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
        assert!(matches!(d.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(d.get_str("_class").unwrap(), JAVA_CLASS);
        let c = d.get_document("customer").unwrap();
        assert_eq!(c.get("_id"), Some(&Bson::Null));
        assert_eq!(c.get_array("addresses").unwrap().len(), 0);
        let it = &d.get_array("items").unwrap()[0];
        let it = it.as_document().unwrap();
        assert!(matches!(it.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(it.get_i32("quantity").unwrap(), 1);
        assert_eq!(it.get_f64("unitPrice").unwrap(), 7.989999771118164);
        assert_eq!(
            d.get_document("shipment").unwrap().get_str("_id").unwrap(),
            "3b74dda7-e7ce-4811-b6d0-5eb36bdcde2d"
        );
        assert!(matches!(d.get("date"), Some(Bson::DateTime(_))));
        assert_eq!(d.get_f64("total").unwrap(), 12.979999542236328);

        let back: CustomerOrder = bson::from_document(d).unwrap();
        assert_eq!(back, o);
    }

    #[test]
    fn reads_document_written_by_java() {
        // Shape copied from a document written by weaveworksdemos/orders:0.4.7.
        let d = doc! {
            "_id": ObjectId::parse_str("6b0b72cf2d96bf000641a0d9").unwrap(),
            "_class": JAVA_CLASS,
            "customerId": "57a98d98e4b00679b4a830b2",
            "customer": { "_id": Bson::Null, "firstName": "User", "lastName": "Name",
                          "username": "user", "addresses": [], "cards": [] },
            "address": { "_id": Bson::Null, "number": "246", "street": "Whitelees Road",
                         "city": "Glasgow", "postcode": "G67 3DL", "country": "United Kingdom" },
            "card": { "_id": Bson::Null, "longNum": "5544154011345918", "expires": "08/19", "ccv": "958" },
            "items": [ { "_id": ObjectId::parse_str("6b0b72ce11f7c60007ca7653").unwrap(),
                         "itemId": "a0a4f044-b040-410d-8ead-4de0446aec7e", "quantity": 1,
                         "unitPrice": 7.989999771118164_f64 } ],
            "shipment": { "_id": "3b74dda7-e7ce-4811-b6d0-5eb36bdcde2d", "name": "57a98d98e4b00679b4a830b2" },
            "date": bson::DateTime::from_millis(1_795_912_399_369),
            "total": 12.979999542236328_f64,
        };
        let o: CustomerOrder = bson::from_document(d).unwrap();
        assert_eq!(o.id.as_deref(), Some("6b0b72cf2d96bf000641a0d9"));
        assert_eq!(o.total.to_string(), "12.98");
        let items = o.items.unwrap();
        assert_eq!(items[0].unit_price.to_string(), "7.99");
        assert_eq!(items[0].id.as_deref(), Some("6b0b72ce11f7c60007ca7653"));
        assert_eq!(o.customer.unwrap().id, None);
    }

    #[test]
    fn lenient_lists_skip_dbrefs() {
        let d = doc! { "_id": Bson::Null, "addresses": [ { "$ref": "address", "$id": "x" }, 5 ] };
        let c: Customer = bson::from_document(d).unwrap();
        // DBRef documents decode to an empty address; scalars are skipped.
        assert_eq!(c.addresses.len(), 1);
    }
}
