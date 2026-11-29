//! Order persistence: MongoDB (production) or an in-memory store (tests / local runs).

use std::{sync::Arc, time::Duration};

use futures_util::TryStreamExt;
use mongodb::{
    Client, Collection,
    bson::{Bson, Document, doc, oid::ObjectId},
    options::{ClientOptions, FindOptions},
};
use tokio::sync::RwLock;

use crate::{
    config::DEFAULT_DATABASE,
    model::{COLLECTION, CustomerOrder, id_to_bson},
};

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Debug)]
pub struct StoreError(pub String);

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

impl From<mongodb::error::Error> for StoreError {
    fn from(e: mongodb::error::Error) -> Self {
        StoreError(e.to_string())
    }
}

/// A sort criterion: Mongo field name and ascending flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortField {
    /// Property name as exposed in JSON (`date`, `customer.username`, `id`, ...).
    pub property: String,
    pub ascending: bool,
}

impl SortField {
    fn mongo_field(&self) -> String {
        if self.property == "id" {
            "_id".to_string()
        } else {
            self.property.clone()
        }
    }
}

fn sort_doc(sort: &[SortField]) -> Option<Document> {
    if sort.is_empty() {
        return None;
    }
    let mut d = Document::new();
    for s in sort {
        d.insert(s.mongo_field(), if s.ascending { 1 } else { -1 });
    }
    Some(d)
}

#[derive(Clone)]
pub enum Store {
    Mongo(Collection<CustomerOrder>, mongodb::Database),
    Memory(Arc<RwLock<Vec<CustomerOrder>>>),
}

impl Store {
    /// Connect lazily to MongoDB (the driver connects on first use, like Spring).
    pub async fn mongo(uri: &str) -> StoreResult<Self> {
        let mut opts = ClientOptions::parse(uri).await?;
        if opts.server_selection_timeout.is_none() {
            // MongoConfiguration.optionsProvider(): serverSelectionTimeout(10000)
            opts.server_selection_timeout = Some(Duration::from_secs(10));
        }
        if opts.app_name.is_none() {
            opts.app_name = Some("orders".to_string());
        }
        let db_name = opts
            .default_database
            .clone()
            .unwrap_or_else(|| DEFAULT_DATABASE.to_string());
        let client = Client::with_options(opts)?;
        let db = client.database(&db_name);
        Ok(Store::Mongo(db.collection(COLLECTION), db))
    }

    pub fn memory() -> Self {
        Store::Memory(Arc::new(RwLock::new(Vec::new())))
    }

    /// Equivalent of the Java health check's `{ buildInfo: 1 }` command.
    pub async fn ping(&self) -> StoreResult<()> {
        match self {
            Store::Mongo(_, db) => {
                db.run_command(doc! { "buildInfo": 1 }).await?;
                Ok(())
            }
            Store::Memory(_) => Ok(()),
        }
    }

    /// Insert a new order, assigning a fresh ObjectId (as Spring Data does).
    pub async fn insert(&self, mut order: CustomerOrder) -> StoreResult<CustomerOrder> {
        if order.id.is_none() {
            order.id = Some(ObjectId::new().to_hex());
        }
        match self {
            Store::Mongo(c, _) => {
                c.insert_one(&order).await?;
            }
            Store::Memory(m) => m.write().await.push(order.clone()),
        }
        Ok(order)
    }

    pub async fn find_by_id(&self, id: &str) -> StoreResult<Option<CustomerOrder>> {
        match self {
            Store::Mongo(c, _) => Ok(c.find_one(doc! { "_id": id_to_bson(id) }).await?),
            Store::Memory(m) => Ok(m
                .read()
                .await
                .iter()
                .find(|o| o.id.as_deref() == Some(id))
                .cloned()),
        }
    }

    pub async fn delete_by_id(&self, id: &str) -> StoreResult<bool> {
        match self {
            Store::Mongo(c, _) => {
                let r = c.delete_one(doc! { "_id": id_to_bson(id) }).await?;
                Ok(r.deleted_count > 0)
            }
            Store::Memory(m) => {
                let mut v = m.write().await;
                let before = v.len();
                v.retain(|o| o.id.as_deref() != Some(id));
                Ok(v.len() != before)
            }
        }
    }

    /// One page of all orders plus the total count.
    pub async fn find_page(
        &self,
        page: u64,
        size: u64,
        sort: &[SortField],
    ) -> StoreResult<(Vec<CustomerOrder>, u64)> {
        match self {
            Store::Mongo(c, _) => {
                let total = c.count_documents(doc! {}).await?;
                let opts = FindOptions::builder()
                    .skip(page.saturating_mul(size))
                    .limit(i64::try_from(size).unwrap_or(i64::MAX))
                    .sort(sort_doc(sort))
                    .build();
                let items = c
                    .find(doc! {})
                    .with_options(opts)
                    .await?
                    .try_collect()
                    .await?;
                Ok((items, total))
            }
            Store::Memory(m) => {
                let mut v = m.read().await.clone();
                memory_sort(&mut v, sort);
                let total = v.len() as u64;
                let skip = usize::try_from(page.saturating_mul(size)).unwrap_or(usize::MAX);
                let items = v
                    .into_iter()
                    .skip(skip)
                    .take(usize::try_from(size).unwrap_or(usize::MAX))
                    .collect();
                Ok((items, total))
            }
        }
    }

    /// `findByCustomerId` (a `null` customer id matches documents without one, like Spring).
    pub async fn find_by_customer_id(
        &self,
        customer_id: Option<&str>,
        sort: &[SortField],
    ) -> StoreResult<Vec<CustomerOrder>> {
        match self {
            Store::Mongo(c, _) => {
                let filter = match customer_id {
                    Some(id) => doc! { "customerId": id },
                    None => doc! { "customerId": Bson::Null },
                };
                let opts = FindOptions::builder().sort(sort_doc(sort)).build();
                Ok(c.find(filter)
                    .with_options(opts)
                    .await?
                    .try_collect()
                    .await?)
            }
            Store::Memory(m) => {
                let mut v: Vec<CustomerOrder> = m
                    .read()
                    .await
                    .iter()
                    .filter(|o| o.customer_id.as_deref() == customer_id)
                    .cloned()
                    .collect();
                memory_sort(&mut v, sort);
                Ok(v)
            }
        }
    }
}

/// Minimal sort support for the in-memory store (top-level properties only).
fn memory_sort(v: &mut [CustomerOrder], sort: &[SortField]) {
    use std::cmp::Ordering;
    v.sort_by(|a, b| {
        for s in sort {
            let ord = match s.property.as_str() {
                "date" => a.date.cmp(&b.date),
                "total" => a.total.partial_cmp(&b.total).unwrap_or(Ordering::Equal),
                "customerId" => a.customer_id.cmp(&b.customer_id),
                "id" => a.id.cmp(&b.id),
                _ => Ordering::Equal,
            };
            let ord = if s.ascending { ord } else { ord.reverse() };
            if ord != Ordering::Equal {
                return ord;
            }
        }
        Ordering::Equal
    });
}
