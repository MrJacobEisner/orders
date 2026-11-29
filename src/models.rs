use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Body accepted by `POST /orders`.
#[derive(Debug, Clone, Deserialize)]
pub struct NewOrderRequest {
    pub customer: Option<String>,
    pub address: Option<String>,
    pub card: Option<String>,
    pub items: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Address {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub number: String,
    #[serde(default)]
    pub street: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub postcode: String,
    #[serde(default)]
    pub country: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Card {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(rename = "longNum", default)]
    pub long_num: String,
    #[serde(default)]
    pub expires: String,
    #[serde(default)]
    pub ccv: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Customer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(rename = "firstName", default)]
    pub first_name: String,
    #[serde(rename = "lastName", default)]
    pub last_name: String,
    #[serde(default)]
    pub username: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<Address>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<Card>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(rename = "itemId", default)]
    pub item_id: String,
    #[serde(default)]
    pub quantity: i32,
    #[serde(rename = "unitPrice", default)]
    pub unit_price: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Shipment {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// Persisted order document (Mongo collection `customerOrder`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CustomerOrder {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(rename = "customerId")]
    pub customer_id: String,
    pub customer: Customer,
    pub address: Address,
    pub card: Card,
    pub items: Vec<Item>,
    pub shipment: Shipment,
    /// Stored as BSON Date; serialized to JSON as ISO-8601 (and also as millis via HAL helpers).
    pub date: DateTime<Utc>,
    pub total: f32,
}

impl CustomerOrder {
    pub fn public_id(&self) -> String {
        self.id.clone().unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentRequest {
    pub address: Address,
    pub card: Card,
    pub customer: Customer,
    pub amount: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentResponse {
    #[serde(default)]
    pub authorised: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheck {
    pub service: String,
    pub status: String,
    /// Matches Java `@JsonFormat(pattern="yyyy-MM-dd'T'HH:mm:ss.SSSXXX")`.
    pub date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub health: Vec<HealthCheck>,
}

/// Shipping fee added to every order (matches Java `calculateTotal`).
pub const SHIPPING_FEE: f32 = 4.99;

pub fn calculate_total(items: &[Item]) -> f32 {
    let items_total: f32 = items
        .iter()
        .map(|i| i.quantity as f32 * i.unit_price)
        .sum();
    items_total + SHIPPING_FEE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_includes_shipping() {
        let items = vec![Item {
            id: Some("1".into()),
            item_id: "sock".into(),
            quantity: 2,
            unit_price: 10.0,
        }];
        let total = calculate_total(&items);
        assert!((total - 24.99).abs() < 0.001);
    }

    #[test]
    fn total_empty_cart_is_shipping_only() {
        assert!((calculate_total(&[]) - 4.99).abs() < 0.001);
    }
}
