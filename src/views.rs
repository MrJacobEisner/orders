//! JSON representations returned to clients.
//!
//! Two flavours exist, matching the Java service:
//! * the `POST /orders` response is the plain entity serialised by Jackson,
//!   so every `id` property is present (and `null` when unknown);
//! * the Spring Data REST resources (`GET /orders...`) hide all `id`
//!   properties and add `_links` instead.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::model::{Address, Card, Customer, CustomerOrder, Item, Shipment};

/// Java `Date` as rendered by Jackson in Spring Boot 1.x: `2026-11-29T00:34:36.720+0000`.
pub fn java_date(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S%.3f+0000").to_string()
}

/// `yyyy-MM-dd'T'HH:mm:ss.SSSXXX` in UTC (used by `/health`).
pub fn health_date(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

type Id<'a> = Option<Option<&'a str>>;

fn id(include: bool, v: &Option<String>) -> Id<'_> {
    include.then_some(v.as_deref())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressView<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Id<'a>,
    number: Option<&'a str>,
    street: Option<&'a str>,
    city: Option<&'a str>,
    postcode: Option<&'a str>,
    country: Option<&'a str>,
}

impl<'a> AddressView<'a> {
    pub fn new(a: &'a Address, ids: bool) -> Self {
        AddressView {
            id: id(ids, &a.id),
            number: a.number.as_deref(),
            street: a.street.as_deref(),
            city: a.city.as_deref(),
            postcode: a.postcode.as_deref(),
            country: a.country.as_deref(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardView<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Id<'a>,
    long_num: Option<&'a str>,
    expires: Option<&'a str>,
    ccv: Option<&'a str>,
}

impl<'a> CardView<'a> {
    pub fn new(c: &'a Card, ids: bool) -> Self {
        CardView {
            id: id(ids, &c.id),
            long_num: c.long_num.as_deref(),
            expires: c.expires.as_deref(),
            ccv: c.ccv.as_deref(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerView<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Id<'a>,
    first_name: Option<&'a str>,
    last_name: Option<&'a str>,
    username: Option<&'a str>,
    addresses: Vec<AddressView<'a>>,
    cards: Vec<CardView<'a>>,
}

impl<'a> CustomerView<'a> {
    pub fn new(c: &'a Customer, ids: bool) -> Self {
        CustomerView {
            id: id(ids, &c.id),
            first_name: c.first_name.as_deref(),
            last_name: c.last_name.as_deref(),
            username: c.username.as_deref(),
            addresses: c
                .addresses
                .iter()
                .map(|a| AddressView::new(a, ids))
                .collect(),
            cards: c.cards.iter().map(|a| CardView::new(a, ids)).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemView<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Id<'a>,
    item_id: Option<&'a str>,
    quantity: i32,
    unit_price: f32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShipmentView<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Id<'a>,
    name: Option<&'a str>,
}

#[derive(Serialize)]
pub struct Href {
    pub href: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub templated: bool,
}

impl Href {
    pub fn new(href: impl Into<String>) -> Self {
        Href {
            href: href.into(),
            templated: false,
        }
    }
    pub fn templated(href: impl Into<String>) -> Self {
        Href {
            href: href.into(),
            templated: true,
        }
    }
}

#[derive(Serialize)]
pub struct OrderLinks {
    #[serde(rename = "self")]
    pub self_: Href,
    pub order: Href,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderView<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Id<'a>,
    customer_id: Option<&'a str>,
    customer: Option<CustomerView<'a>>,
    address: Option<AddressView<'a>>,
    card: Option<CardView<'a>>,
    items: Option<Vec<ItemView<'a>>>,
    shipment: Option<ShipmentView<'a>>,
    date: Option<String>,
    total: f32,
    #[serde(rename = "_links", skip_serializing_if = "Option::is_none")]
    links: Option<OrderLinks>,
}

impl<'a> OrderView<'a> {
    fn build(o: &'a CustomerOrder, ids: bool, links: Option<OrderLinks>) -> Self {
        OrderView {
            id: id(ids, &o.id),
            customer_id: o.customer_id.as_deref(),
            customer: o.customer.as_ref().map(|c| CustomerView::new(c, ids)),
            address: o.address.as_ref().map(|a| AddressView::new(a, ids)),
            card: o.card.as_ref().map(|c| CardView::new(c, ids)),
            items: o.items.as_ref().map(|items| {
                items
                    .iter()
                    .map(|i: &'a Item| ItemView {
                        id: id(ids, &i.id),
                        item_id: i.item_id.as_deref(),
                        quantity: i.quantity,
                        unit_price: i.unit_price,
                    })
                    .collect()
            }),
            shipment: o.shipment.as_ref().map(|s: &'a Shipment| ShipmentView {
                id: id(ids, &s.id),
                name: s.name.as_deref(),
            }),
            date: o
                .date
                .and_then(|d| DateTime::from_timestamp_millis(d.timestamp_millis()))
                .map(java_date),
            total: o.total,
            links,
        }
    }

    /// Plain entity, as returned by `POST /orders`.
    pub fn entity(o: &'a CustomerOrder) -> Self {
        Self::build(o, true, None)
    }

    /// Spring Data REST resource with `_links` (`base` is e.g. `http://orders`).
    pub fn resource(o: &'a CustomerOrder, base: &str) -> Self {
        let href = format!("{base}/orders/{}", o.id.as_deref().unwrap_or_default());
        Self::build(
            o,
            false,
            Some(OrderLinks {
                self_: Href::new(href.clone()),
                order: Href::new(href),
            }),
        )
    }
}
