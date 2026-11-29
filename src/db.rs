use futures::TryStreamExt;
use mongodb::bson::{doc, Bson, DateTime as BsonDateTime};
use mongodb::options::{ClientOptions, FindOptions, ReplaceOptions};
use mongodb::{Client, Collection, Database};
use thiserror::Error;

use crate::models::{Address, Card, Customer, CustomerOrder, Item, Shipment};
use chrono::{TimeZone, Utc};

const COLLECTION: &str = "customerOrder";

#[derive(Debug, Error)]
pub enum DbError {
    #[error("mongo error: {0}")]
    Mongo(#[from] mongodb::error::Error),
    #[error("not found")]
    NotFound,
    #[error("serialization: {0}")]
    Serde(String),
}

#[derive(Clone)]
pub struct OrderStore {
    db: Database,
    collection: Collection<mongodb::bson::Document>,
}

impl OrderStore {
    pub async fn connect(uri: &str) -> Result<Self, DbError> {
        let mut opts = ClientOptions::parse(uri).await?;
        opts.app_name = Some("orders".into());
        opts.server_selection_timeout = Some(std::time::Duration::from_secs(10));
        let client = Client::with_options(opts)?;
        let db_name = client
            .default_database()
            .map(|d| d.name().to_string())
            .unwrap_or_else(|| {
                uri.rsplit('/')
                    .next()
                    .and_then(|s| {
                        let name = s.split('?').next().unwrap_or(s);
                        if name.is_empty() || name.contains('@') || name.contains(':') {
                            None
                        } else {
                            Some(name.to_string())
                        }
                    })
                    .unwrap_or_else(|| "data".to_string())
            });
        let db = client.database(&db_name);
        let collection = db.collection(COLLECTION);
        Ok(Self { db, collection })
    }

    pub fn collection(&self) -> &Collection<mongodb::bson::Document> {
        &self.collection
    }

    pub async fn ping(&self) -> Result<(), DbError> {
        self.db
            .run_command(doc! { "buildInfo": 1 }, None)
            .await?;
        Ok(())
    }

    pub async fn save(&self, order: &CustomerOrder) -> Result<CustomerOrder, DbError> {
        let id = order
            .id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut doc = order_to_doc(order);
        doc.insert("_id", &id);
        let opts = ReplaceOptions::builder().upsert(true).build();
        self.collection
            .replace_one(doc! { "_id": &id }, doc, opts)
            .await?;
        let mut saved = order.clone();
        saved.id = Some(id);
        Ok(saved)
    }

    pub async fn find_by_id(&self, id: &str) -> Result<CustomerOrder, DbError> {
        let doc = self
            .collection
            .find_one(doc! { "_id": id }, None)
            .await?
            .ok_or(DbError::NotFound)?;
        doc_to_order(doc)
    }

    pub async fn find_all(&self) -> Result<Vec<CustomerOrder>, DbError> {
        let opts = FindOptions::builder()
            .sort(doc! { "date": -1 })
            .build();
        let mut cursor = self.collection.find(None, opts).await?;
        let mut out = Vec::new();
        while let Some(doc) = cursor.try_next().await? {
            out.push(doc_to_order(doc)?);
        }
        Ok(out)
    }

    pub async fn find_by_customer_id(
        &self,
        customer_id: &str,
        sort_date_asc: Option<bool>,
    ) -> Result<Vec<CustomerOrder>, DbError> {
        let sort = match sort_date_asc {
            Some(true) => doc! { "date": 1 },
            Some(false) => doc! { "date": -1 },
            None => doc! { "date": -1 },
        };
        let opts = FindOptions::builder().sort(sort).build();
        let mut cursor = self
            .collection
            .find(doc! { "customerId": customer_id }, opts)
            .await?;
        let mut out = Vec::new();
        while let Some(doc) = cursor.try_next().await? {
            out.push(doc_to_order(doc)?);
        }
        Ok(out)
    }
}

fn order_to_doc(order: &CustomerOrder) -> mongodb::bson::Document {
    let mut doc = doc! {
        "customerId": &order.customer_id,
        "total": order.total as f64,
        "date": BsonDateTime::from_millis(order.date.timestamp_millis()),
        "customer": customer_to_bson(&order.customer),
        "address": address_to_bson(&order.address),
        "card": card_to_bson(&order.card),
        "shipment": {
            "id": &order.shipment.id,
            "name": &order.shipment.name,
        },
    };
    let items: Vec<Bson> = order.items.iter().map(item_to_bson).collect();
    doc.insert("items", items);
    doc
}

fn customer_to_bson(c: &Customer) -> Bson {
    let mut d = doc! {
        "firstName": &c.first_name,
        "lastName": &c.last_name,
        "username": &c.username,
    };
    if let Some(id) = &c.id {
        d.insert("id", id);
    }
    Bson::Document(d)
}

fn address_to_bson(a: &Address) -> Bson {
    let mut d = doc! {
        "number": &a.number,
        "street": &a.street,
        "city": &a.city,
        "postcode": &a.postcode,
        "country": &a.country,
    };
    if let Some(id) = &a.id {
        d.insert("id", id);
    }
    Bson::Document(d)
}

fn card_to_bson(c: &Card) -> Bson {
    let mut d = doc! {
        "longNum": &c.long_num,
        "expires": &c.expires,
        "ccv": &c.ccv,
    };
    if let Some(id) = &c.id {
        d.insert("id", id);
    }
    Bson::Document(d)
}

fn item_to_bson(i: &Item) -> Bson {
    let mut d = doc! {
        "itemId": &i.item_id,
        "quantity": i.quantity,
        "unitPrice": i.unit_price as f64,
    };
    if let Some(id) = &i.id {
        d.insert("id", id);
    }
    Bson::Document(d)
}

fn doc_to_order(doc: mongodb::bson::Document) -> Result<CustomerOrder, DbError> {
    let id = match doc.get("_id") {
        Some(Bson::String(s)) => Some(s.clone()),
        Some(Bson::ObjectId(oid)) => Some(oid.to_hex()),
        _ => None,
    };
    let customer_id = doc
        .get_str("customerId")
        .map_err(|e| DbError::Serde(e.to_string()))?
        .to_string();
    let total = match doc.get("total") {
        Some(Bson::Double(v)) => *v as f32,
        Some(Bson::Int32(v)) => *v as f32,
        Some(Bson::Int64(v)) => *v as f32,
        _ => 0.0,
    };
    let date = match doc.get("date") {
        Some(Bson::DateTime(dt)) => Utc
            .timestamp_millis_opt(dt.timestamp_millis())
            .single()
            .unwrap_or_else(Utc::now),
        _ => Utc::now(),
    };

    Ok(CustomerOrder {
        id,
        customer_id,
        customer: parse_customer(doc.get("customer"))?,
        address: parse_address(doc.get("address"))?,
        card: parse_card(doc.get("card"))?,
        items: parse_items(doc.get("items"))?,
        shipment: parse_shipment(doc.get("shipment"))?,
        date,
        total,
    })
}

fn parse_customer(v: Option<&Bson>) -> Result<Customer, DbError> {
    let d = v
        .and_then(|b| b.as_document())
        .ok_or_else(|| DbError::Serde("customer".into()))?;
    Ok(Customer {
        id: d.get_str("id").ok().map(str::to_string),
        first_name: d.get_str("firstName").unwrap_or("").to_string(),
        last_name: d.get_str("lastName").unwrap_or("").to_string(),
        username: d.get_str("username").unwrap_or("").to_string(),
        addresses: vec![],
        cards: vec![],
    })
}

fn parse_address(v: Option<&Bson>) -> Result<Address, DbError> {
    let d = v
        .and_then(|b| b.as_document())
        .ok_or_else(|| DbError::Serde("address".into()))?;
    Ok(Address {
        id: d.get_str("id").ok().map(str::to_string),
        number: d.get_str("number").unwrap_or("").to_string(),
        street: d.get_str("street").unwrap_or("").to_string(),
        city: d.get_str("city").unwrap_or("").to_string(),
        postcode: d.get_str("postcode").unwrap_or("").to_string(),
        country: d.get_str("country").unwrap_or("").to_string(),
    })
}

fn parse_card(v: Option<&Bson>) -> Result<Card, DbError> {
    let d = v
        .and_then(|b| b.as_document())
        .ok_or_else(|| DbError::Serde("card".into()))?;
    Ok(Card {
        id: d.get_str("id").ok().map(str::to_string),
        long_num: d.get_str("longNum").unwrap_or("").to_string(),
        expires: d.get_str("expires").unwrap_or("").to_string(),
        ccv: d.get_str("ccv").unwrap_or("").to_string(),
    })
}

fn parse_shipment(v: Option<&Bson>) -> Result<Shipment, DbError> {
    let empty = doc! {};
    let d = v.and_then(|b| b.as_document()).unwrap_or(&empty);
    Ok(Shipment {
        id: d.get_str("id").unwrap_or("").to_string(),
        name: d.get_str("name").unwrap_or("").to_string(),
    })
}

fn parse_items(v: Option<&Bson>) -> Result<Vec<Item>, DbError> {
    let arr = match v {
        Some(Bson::Array(a)) => a,
        _ => return Ok(vec![]),
    };
    let mut items = Vec::new();
    for b in arr {
        if let Some(d) = b.as_document() {
            let unit_price = match d.get("unitPrice") {
                Some(Bson::Double(v)) => *v as f32,
                Some(Bson::Int32(v)) => *v as f32,
                Some(Bson::Int64(v)) => *v as f32,
                _ => 0.0,
            };
            let quantity = match d.get("quantity") {
                Some(Bson::Int32(v)) => *v,
                Some(Bson::Int64(v)) => *v as i32,
                Some(Bson::Double(v)) => *v as i32,
                _ => 0,
            };
            items.push(Item {
                id: d.get_str("id").ok().map(str::to_string),
                item_id: d.get_str("itemId").unwrap_or("").to_string(),
                quantity,
                unit_price,
            });
        }
    }
    Ok(items)
}
