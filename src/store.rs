//! Persistence for `CustomerOrder`s: MongoDB in production, in-memory for tests.

use crate::hal::SortOrder;
use crate::model::{id_to_bson, CustomerOrder, COLLECTION};
use crate::mongo::{MongoClient, MongoError};
use async_trait::async_trait;
use bson::{doc, Bson};
use std::sync::Mutex;

pub type StoreResult<T> = Result<T, MongoError>;

#[async_trait]
pub trait OrderStore: Send + Sync {
    async fn insert(&self, order: &CustomerOrder) -> StoreResult<()>;
    async fn find_page(
        &self,
        sort: &[SortOrder],
        skip: u64,
        limit: u64,
    ) -> StoreResult<Vec<CustomerOrder>>;
    async fn count(&self) -> StoreResult<u64>;
    async fn find_by_id(&self, id: &str) -> StoreResult<Option<CustomerOrder>>;
    async fn find_by_customer_id(
        &self,
        customer_id: Option<&str>,
        sort: &[SortOrder],
    ) -> StoreResult<Vec<CustomerOrder>>;
    async fn delete(&self, id: &str) -> StoreResult<bool>;
    /// Equivalent of the Java health check's `{ buildInfo: 1 }` command.
    async fn ping(&self) -> StoreResult<()>;
}

pub struct MongoStore {
    client: MongoClient,
}

impl MongoStore {
    pub fn new(client: MongoClient) -> Self {
        MongoStore { client }
    }
}

#[async_trait]
impl OrderStore for MongoStore {
    async fn insert(&self, order: &CustomerOrder) -> StoreResult<()> {
        self.client
            .insert_one(COLLECTION, order.to_document())
            .await
    }

    async fn find_page(
        &self,
        sort: &[SortOrder],
        skip: u64,
        limit: u64,
    ) -> StoreResult<Vec<CustomerOrder>> {
        let docs = self
            .client
            .find(
                COLLECTION,
                doc! {},
                Some(crate::hal::mongo_sort(sort)),
                skip,
                Some(limit),
            )
            .await?;
        Ok(docs.iter().map(CustomerOrder::from_document).collect())
    }

    async fn count(&self) -> StoreResult<u64> {
        self.client.count(COLLECTION, doc! {}).await
    }

    async fn find_by_id(&self, id: &str) -> StoreResult<Option<CustomerOrder>> {
        let docs = self
            .client
            .find(COLLECTION, doc! { "_id": id_to_bson(id) }, None, 0, Some(1))
            .await?;
        Ok(docs.first().map(CustomerOrder::from_document))
    }

    async fn find_by_customer_id(
        &self,
        customer_id: Option<&str>,
        sort: &[SortOrder],
    ) -> StoreResult<Vec<CustomerOrder>> {
        let value = customer_id
            .map(|c| Bson::String(c.to_string()))
            .unwrap_or(Bson::Null);
        let docs = self
            .client
            .find(
                COLLECTION,
                doc! { "customerId": value },
                Some(crate::hal::mongo_sort(sort)),
                0,
                None,
            )
            .await?;
        Ok(docs.iter().map(CustomerOrder::from_document).collect())
    }

    async fn delete(&self, id: &str) -> StoreResult<bool> {
        Ok(self
            .client
            .delete_one(COLLECTION, doc! { "_id": id_to_bson(id) })
            .await?
            > 0)
    }

    async fn ping(&self) -> StoreResult<()> {
        self.client.build_info().await.map(|_| ())
    }
}

/// Process-local store used by the test-suite.
#[derive(Default)]
pub struct MemoryStore {
    orders: Mutex<Vec<CustomerOrder>>,
    pub unavailable: std::sync::atomic::AtomicBool,
}

impl MemoryStore {
    fn check(&self) -> StoreResult<()> {
        if self.unavailable.load(std::sync::atomic::Ordering::Relaxed) {
            Err(MongoError::Timeout)
        } else {
            Ok(())
        }
    }

    pub fn all(&self) -> Vec<CustomerOrder> {
        self.orders.lock().unwrap().clone()
    }

    fn sorted(mut orders: Vec<CustomerOrder>, sort: &[SortOrder]) -> Vec<CustomerOrder> {
        for order in sort.iter().rev() {
            let key = |o: &CustomerOrder| -> String {
                let json = serde_json::Value::Object(o.to_json(crate::model::View::Entity));
                let pointer = format!("/{}", order.property.replace('.', "/"));
                match json.pointer(&pointer) {
                    Some(serde_json::Value::Number(n)) => {
                        format!("{:020.6}", n.as_f64().unwrap_or(0.0))
                    }
                    Some(v) => v.to_string(),
                    None => String::new(),
                }
            };
            orders.sort_by(|a, b| {
                let ord = key(a).cmp(&key(b));
                if order.ascending {
                    ord
                } else {
                    ord.reverse()
                }
            });
        }
        orders
    }
}

#[async_trait]
impl OrderStore for MemoryStore {
    async fn insert(&self, order: &CustomerOrder) -> StoreResult<()> {
        self.check()?;
        self.orders.lock().unwrap().push(order.clone());
        Ok(())
    }

    async fn find_page(
        &self,
        sort: &[SortOrder],
        skip: u64,
        limit: u64,
    ) -> StoreResult<Vec<CustomerOrder>> {
        self.check()?;
        Ok(Self::sorted(self.all(), sort)
            .into_iter()
            .skip(skip as usize)
            .take(limit as usize)
            .collect())
    }

    async fn count(&self) -> StoreResult<u64> {
        self.check()?;
        Ok(self.orders.lock().unwrap().len() as u64)
    }

    async fn find_by_id(&self, id: &str) -> StoreResult<Option<CustomerOrder>> {
        self.check()?;
        Ok(self.all().into_iter().find(|o| o.id.as_deref() == Some(id)))
    }

    async fn find_by_customer_id(
        &self,
        customer_id: Option<&str>,
        sort: &[SortOrder],
    ) -> StoreResult<Vec<CustomerOrder>> {
        self.check()?;
        let matching = self
            .all()
            .into_iter()
            .filter(|o| o.customer_id.as_deref() == customer_id)
            .collect();
        Ok(Self::sorted(matching, sort))
    }

    async fn delete(&self, id: &str) -> StoreResult<bool> {
        self.check()?;
        let mut orders = self.orders.lock().unwrap();
        let before = orders.len();
        orders.retain(|o| o.id.as_deref() != Some(id));
        Ok(orders.len() != before)
    }

    async fn ping(&self) -> StoreResult<()> {
        self.check()
    }
}
