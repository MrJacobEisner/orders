//! Order persistence: MongoDB (production) or an in-memory store (tests).

use crate::model::{id_to_bson, CustomerOrder};
use crate::mongo::MongoClient;
use bson::{doc, oid::ObjectId, Bson, Document};
use std::cmp::Ordering;
use std::sync::{Arc, Mutex};

/// Spring Data MongoDB collection name for `CustomerOrder`.
pub const COLLECTION: &str = "customerOrder";

pub type StoreError = Box<dyn std::error::Error + Send + Sync>;

/// Sort order: (property, ascending).
pub type Sort = [(String, bool)];

#[derive(Clone)]
pub enum Store {
    Mongo(Arc<MongoClient>),
    Memory(Arc<MemoryStore>),
}

fn field_name(property: &str) -> &str {
    if property == "id" {
        "_id"
    } else {
        property
    }
}

fn sort_document(sort: &Sort) -> Document {
    let mut d = Document::new();
    for (property, asc) in sort {
        d.insert(field_name(property), if *asc { 1 } else { -1 });
    }
    d
}

impl Store {
    pub fn memory() -> Self {
        Store::Memory(Arc::new(MemoryStore::default()))
    }

    /// Assigns a new ObjectId and inserts the order.
    pub async fn insert(&self, order: &mut CustomerOrder) -> Result<(), StoreError> {
        order.id = Some(ObjectId::new().to_hex());
        let document = order.to_document();
        match self {
            Store::Mongo(m) => m.insert_one(COLLECTION, document).await?,
            Store::Memory(m) => m.docs.lock().expect("lock").push(document),
        }
        Ok(())
    }

    pub async fn find_by_id(&self, id: &str) -> Result<Option<CustomerOrder>, StoreError> {
        let filter = doc! { "_id": id_to_bson(Some(id)) };
        let docs = match self {
            Store::Mongo(m) => m.find(COLLECTION, filter, None, 0, Some(1)).await?,
            Store::Memory(m) => m.find(&filter, &[], 0, Some(1)),
        };
        Ok(docs.first().map(CustomerOrder::from_document))
    }

    /// One page of all orders plus the total number of orders.
    pub async fn find_page(
        &self,
        sort: &Sort,
        skip: u64,
        limit: u64,
    ) -> Result<(Vec<CustomerOrder>, u64), StoreError> {
        let (docs, total) = match self {
            Store::Mongo(m) => {
                let total = m.count(COLLECTION, Document::new()).await?;
                let docs = m
                    .find(COLLECTION, Document::new(), Some(sort_document(sort)), skip, Some(limit))
                    .await?;
                (docs, total)
            }
            Store::Memory(m) => {
                let total = m.docs.lock().expect("lock").len() as u64;
                (m.find(&Document::new(), sort, skip, Some(limit)), total)
            }
        };
        Ok((docs.iter().map(CustomerOrder::from_document).collect(), total))
    }

    /// Spring Data derived query `findByCustomerId` (a missing parameter
    /// matches documents whose customerId is null or absent).
    pub async fn find_by_customer_id(&self, customer_id: Option<&str>) -> Result<Vec<CustomerOrder>, StoreError> {
        let value = customer_id.map(Bson::from).unwrap_or(Bson::Null);
        let filter = doc! { "customerId": value };
        let docs = match self {
            Store::Mongo(m) => m.find(COLLECTION, filter, None, 0, None).await?,
            Store::Memory(m) => m.find(&filter, &[], 0, None),
        };
        Ok(docs.iter().map(CustomerOrder::from_document).collect())
    }

    pub async fn delete_by_id(&self, id: &str) -> Result<bool, StoreError> {
        let filter = doc! { "_id": id_to_bson(Some(id)) };
        Ok(match self {
            Store::Mongo(m) => m.delete_one(COLLECTION, filter).await? > 0,
            Store::Memory(m) => {
                let mut docs = m.docs.lock().expect("lock");
                let before = docs.len();
                if let Some(pos) = docs.iter().position(|d| matches(d, &filter)) {
                    docs.remove(pos);
                }
                docs.len() < before
            }
        })
    }

    pub async fn ping(&self) -> Result<(), StoreError> {
        match self {
            Store::Mongo(m) => {
                m.ping().await?;
            }
            Store::Memory(m) => {
                if !m.healthy() {
                    return Err("memory store marked unhealthy".into());
                }
            }
        }
        Ok(())
    }
}

/// In-memory document store with MongoDB-like equality matching and sorting.
#[derive(Default)]
pub struct MemoryStore {
    docs: Mutex<Vec<Document>>,
    unhealthy: std::sync::atomic::AtomicBool,
}

impl MemoryStore {
    pub fn set_healthy(&self, healthy: bool) {
        self.unhealthy
            .store(!healthy, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn healthy(&self) -> bool {
        !self.unhealthy.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn documents(&self) -> Vec<Document> {
        self.docs.lock().expect("lock").clone()
    }

    pub fn insert_document(&self, d: Document) {
        self.docs.lock().expect("lock").push(d);
    }

    fn find(&self, filter: &Document, sort: &Sort, skip: u64, limit: Option<u64>) -> Vec<Document> {
        let mut docs: Vec<Document> = self
            .docs
            .lock()
            .expect("lock")
            .iter()
            .filter(|d| matches(d, filter))
            .cloned()
            .collect();
        if !sort.is_empty() {
            docs.sort_by(|a, b| {
                for (property, asc) in sort {
                    let f = field_name(property);
                    let o = compare(a.get(f), b.get(f));
                    if o != Ordering::Equal {
                        return if *asc { o } else { o.reverse() };
                    }
                }
                Ordering::Equal
            });
        }
        docs.into_iter()
            .skip(skip as usize)
            .take(limit.map(|l| l as usize).unwrap_or(usize::MAX))
            .collect()
    }
}

fn matches(d: &Document, filter: &Document) -> bool {
    filter.iter().all(|(k, v)| match (d.get(k), v) {
        (None, Bson::Null) | (Some(Bson::Null), Bson::Null) => true,
        (Some(actual), expected) => actual == expected,
        (None, _) => false,
    })
}

fn type_rank(b: Option<&Bson>) -> u8 {
    match b {
        None | Some(Bson::Null) => 0,
        Some(Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_)) => 1,
        Some(Bson::String(_)) => 2,
        Some(Bson::Document(_)) => 3,
        Some(Bson::Array(_)) => 4,
        Some(Bson::ObjectId(_)) => 5,
        Some(Bson::Boolean(_)) => 6,
        Some(Bson::DateTime(_)) => 7,
        _ => 8,
    }
}

fn num(b: &Bson) -> f64 {
    match b {
        Bson::Int32(v) => *v as f64,
        Bson::Int64(v) => *v as f64,
        Bson::Double(v) => *v,
        _ => 0.0,
    }
}

fn compare(a: Option<&Bson>, b: Option<&Bson>) -> Ordering {
    let (ra, rb) = (type_rank(a), type_rank(b));
    if ra != rb {
        return ra.cmp(&rb);
    }
    match (a, b) {
        (Some(Bson::String(x)), Some(Bson::String(y))) => x.cmp(y),
        (Some(Bson::ObjectId(x)), Some(Bson::ObjectId(y))) => x.bytes().cmp(&y.bytes()),
        (Some(Bson::Boolean(x)), Some(Bson::Boolean(y))) => x.cmp(y),
        (Some(Bson::DateTime(x)), Some(Bson::DateTime(y))) => x.cmp(y),
        (Some(x), Some(y)) if ra == 1 => num(x).partial_cmp(&num(y)).unwrap_or(Ordering::Equal),
        _ => Ordering::Equal,
    }
}
