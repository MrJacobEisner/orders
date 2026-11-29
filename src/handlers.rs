//! HTTP API, wire-compatible with the Spring Boot / Spring Data REST service.

use crate::downstream::{CallError, Downstream, APPLICATION_JSON, HAL_JSON};
use crate::error::{spring_error, HAL_JSON_UTF8, JSON_UTF8};
use crate::json::to_jackson_pretty;
use crate::metrics::{route_label, Metrics};
use crate::model::{
    calculate_total, parse_id, Address, Card, Customer, CustomerOrder, Item, Json, Link, Links,
    OrderJson, Shipment,
};
use crate::store::Store;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_PAGE_SIZE: u64 = 20;
const MAX_PAGE_SIZE: u64 = 1000;
const HEALTH_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    downstream: Downstream,
    metrics: Metrics,
    service_name: String,
}

impl AppState {
    pub fn new(store: Store, downstream: Downstream, service_name: impl Into<String>) -> Self {
        AppState {
            inner: Arc::new(Inner {
                store,
                downstream,
                metrics: Metrics::new(),
                service_name: service_name.into(),
            }),
        }
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(root).fallback(method_not_allowed))
        .route("/health", get(health).fallback(method_not_allowed))
        .route("/metrics", get(metrics))
        .route(
            "/orders",
            get(list_orders).post(create_order).fallback(method_not_allowed),
        )
        .route("/orders/search", get(search_root).fallback(method_not_allowed))
        .route(
            "/orders/search/customerId",
            get(search_by_customer).fallback(method_not_allowed),
        )
        .route(
            "/orders/{id}",
            get(get_order).delete(delete_order).fallback(method_not_allowed),
        )
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(state.clone(), track_metrics))
        .with_state(state)
}

async fn track_metrics(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    let route = route_label(req.uri().path());
    let resp = next.run(req).await;
    if let Some(route) = route {
        st.inner.metrics.observe(
            &st.inner.service_name,
            method.as_str(),
            route,
            resp.status().as_u16(),
            start.elapsed().as_secs_f64(),
        );
    }
    resp
}

fn hal<T: Serialize + ?Sized>(status: StatusCode, body: &T) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, HAL_JSON_UTF8)],
        to_jackson_pretty(body),
    )
        .into_response()
}

fn empty(status: StatusCode) -> Response {
    status.into_response()
}

/// Base URL for links, derived from the request like Spring HATEOAS does.
fn base_url(headers: &HeaderMap) -> String {
    let first = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let proto = first("x-forwarded-proto").unwrap_or_else(|| "http".to_string());
    let host = first("x-forwarded-host")
        .or_else(|| first("host"))
        .unwrap_or_else(|| "localhost".to_string());
    format!("{proto}://{host}")
}

fn store_failure(e: impl std::fmt::Display, path: &str) -> Response {
    tracing::error!("store error on {path}: {e}");
    spring_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        Some("org.springframework.dao.DataAccessResourceFailureException"),
        Some(&e.to_string()),
        path,
        HAL_JSON_UTF8,
    )
}

async fn not_found(uri: Uri) -> Response {
    spring_error(StatusCode::NOT_FOUND, None, None, uri.path(), HAL_JSON_UTF8)
}

async fn method_not_allowed(method: Method, uri: Uri) -> Response {
    spring_error(
        StatusCode::METHOD_NOT_ALLOWED,
        Some("org.springframework.web.HttpRequestMethodNotSupportedException"),
        Some(&format!("Request method '{method}' not supported")),
        uri.path(),
        JSON_UTF8,
    )
}

// ---------------------------------------------------------------------------
// Root, health, metrics

async fn root(headers: HeaderMap) -> Response {
    let base = base_url(&headers);
    hal(
        StatusCode::OK,
        &Body::new().links(Links(vec![
            Link::templated("customerOrders", format!("{base}/orders{{?page,size,sort}}")),
            Link::new("profile", format!("{base}/profile")),
        ])),
    )
}

#[derive(Serialize)]
struct HealthCheck {
    service: &'static str,
    status: &'static str,
    date: String,
}

#[derive(Serialize)]
struct HealthBody {
    health: Vec<HealthCheck>,
}

async fn health(State(st): State<AppState>) -> Response {
    let date = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let db_ok = matches!(
        tokio::time::timeout(HEALTH_TIMEOUT, st.inner.store.ping()).await,
        Ok(Ok(()))
    );
    let body = HealthBody {
        health: vec![
            HealthCheck { service: "orders", status: "OK", date: date.clone() },
            HealthCheck { service: "orders-db", status: if db_ok { "OK" } else { "err" }, date },
        ],
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, JSON_UTF8)],
        serde_json::to_string(&body).expect("health serializes"),
    )
        .into_response()
}

async fn metrics(State(st): State<AppState>) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        st.inner.metrics.render(),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// HAL collection bodies

#[derive(Serialize)]
struct PageMeta {
    size: u64,
    #[serde(rename = "totalElements")]
    total_elements: u64,
    #[serde(rename = "totalPages")]
    total_pages: u64,
    number: u64,
}

/// `{ "_embedded": { "customerOrders": [...] }, "_links": {...}, "page": {...} }`
struct Body<'a> {
    orders: Option<Vec<OrderJson<'a>>>,
    links: Links,
    page: Option<PageMeta>,
}

impl<'a> Body<'a> {
    fn new() -> Self {
        Body { orders: None, links: Links(Vec::new()), page: None }
    }

    fn orders(mut self, orders: Vec<OrderJson<'a>>) -> Self {
        self.orders = Some(orders);
        self
    }

    fn links(mut self, links: Links) -> Self {
        self.links = links;
        self
    }
}

impl Serialize for Body<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        struct Embedded<'b, 'c>(&'b [OrderJson<'c>]);
        impl Serialize for Embedded<'_, '_> {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let mut m = s.serialize_map(Some(1))?;
                m.serialize_entry("customerOrders", self.0)?;
                m.end()
            }
        }
        let mut m = s.serialize_map(None)?;
        if let Some(orders) = &self.orders {
            m.serialize_entry("_embedded", &Embedded(orders))?;
        }
        m.serialize_entry("_links", &self.links)?;
        if let Some(page) = &self.page {
            m.serialize_entry("page", page)?;
        }
        m.end()
    }
}

/// Spring Data `Pageable` resolved from `page`, `size` and `sort` parameters.
#[derive(Debug, PartialEq)]
struct PageRequest {
    page: u64,
    size: u64,
    sort: Vec<(String, bool)>,
}

impl PageRequest {
    fn parse(query: Option<&str>) -> Self {
        let mut req = PageRequest { page: 0, size: DEFAULT_PAGE_SIZE, sort: Vec::new() };
        let bounded = |v: &str| v.trim().parse::<i64>().map(|n| n.clamp(0, i32::MAX as i64) as u64).unwrap_or(0);
        for (k, v) in form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
            match k.as_ref() {
                "page" => req.page = bounded(&v),
                "size" => {
                    let size = bounded(&v);
                    req.size = if size < 1 { DEFAULT_PAGE_SIZE } else { size.min(MAX_PAGE_SIZE) };
                }
                "sort" => {
                    let parts: Vec<&str> = v.split(',').map(str::trim).collect();
                    let (props, asc) = match parts.last().map(|d| d.to_ascii_lowercase()) {
                        Some(d) if d == "asc" => (&parts[..parts.len() - 1], true),
                        Some(d) if d == "desc" => (&parts[..parts.len() - 1], false),
                        _ => (&parts[..], true),
                    };
                    req.sort.extend(
                        props
                            .iter()
                            .filter(|p| !p.is_empty())
                            .map(|p| (p.to_string(), asc)),
                    );
                }
                _ => {}
            }
        }
        req
    }

    /// Sort rendered the way Spring HATEOAS folds it into link parameters.
    fn sort_query(&self) -> String {
        let mut out = String::new();
        let mut i = 0;
        while i < self.sort.len() {
            let asc = self.sort[i].1;
            let mut props = Vec::new();
            while i < self.sort.len() && self.sort[i].1 == asc {
                props.push(self.sort[i].0.as_str());
                i += 1;
            }
            out.push_str(&format!("&sort={},{}", props.join(","), if asc { "asc" } else { "desc" }));
        }
        out
    }
}

async fn list_orders(State(st): State<AppState>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    let base = base_url(&headers);
    let req = PageRequest::parse(query.as_deref());
    let skip = req.page.saturating_mul(req.size);
    let (orders, total) = match st.inner.store.find_page(&req.sort, skip, req.size).await {
        Ok(r) => r,
        Err(e) => return store_failure(e, "/orders"),
    };
    let total_pages = total.div_ceil(req.size);
    let has_previous = req.page > 0;
    let has_next = req.page + 1 < total_pages;
    let navigable = has_previous || has_next;
    let sort = req.sort_query();
    let page_link = |page: u64| format!("{base}/orders?page={page}&size={}{sort}", req.size);

    let mut links = Vec::new();
    if navigable {
        links.push(Link::new("first", page_link(0)));
    }
    if has_previous {
        links.push(Link::new("prev", page_link(req.page - 1)));
    }
    links.push(Link::new("self", format!("{base}/orders")));
    if has_next {
        links.push(Link::new("next", page_link(req.page + 1)));
    }
    if navigable {
        links.push(Link::new("last", page_link(total_pages.saturating_sub(1))));
    }
    links.push(Link::new("profile", format!("{base}/profile/orders")));
    links.push(Link::new("search", format!("{base}/orders/search")));

    let mut body = Body::new()
        .orders(orders.iter().map(|o| OrderJson::hal(o, &base)).collect())
        .links(Links(links));
    body.page = Some(PageMeta {
        size: req.size,
        total_elements: total,
        total_pages,
        number: req.page,
    });
    hal(StatusCode::OK, &body)
}

async fn search_root(headers: HeaderMap) -> Response {
    let base = base_url(&headers);
    hal(
        StatusCode::OK,
        &Body::new().links(Links(vec![
            Link::templated("findByCustomerId", format!("{base}/orders/search/customerId{{?custId}}")),
            Link::new("self", format!("{base}/orders/search")),
        ])),
    )
}

/// `findByCustomerId` returns a List, so Spring Data REST ignores `sort`
/// and paging here and responds without a `page` block.
async fn search_by_customer(
    State(st): State<AppState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let base = base_url(&headers);
    let customer_id = form_urlencoded::parse(query.as_deref().unwrap_or("").as_bytes())
        .find(|(k, _)| k == "custId")
        .map(|(_, v)| v.into_owned());
    let orders = match st.inner.store.find_by_customer_id(customer_id.as_deref()).await {
        Ok(o) => o,
        Err(e) => return store_failure(e, "/orders/search/customerId"),
    };
    let self_href = match query.as_deref() {
        Some(q) if !q.is_empty() => format!("{base}/orders/search/customerId?{q}"),
        _ => format!("{base}/orders/search/customerId"),
    };
    hal(
        StatusCode::OK,
        &Body::new()
            .orders(orders.iter().map(|o| OrderJson::hal(o, &base)).collect())
            .links(Links(vec![Link::new("self", self_href)])),
    )
}

async fn get_order(State(st): State<AppState>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    match st.inner.store.find_by_id(&id).await {
        Ok(Some(order)) => hal(StatusCode::OK, &OrderJson::hal(&order, &base_url(&headers))),
        Ok(None) => empty(StatusCode::NOT_FOUND),
        Err(e) => store_failure(e, &format!("/orders/{id}")),
    }
}

async fn delete_order(State(st): State<AppState>, Path(id): Path<String>) -> Response {
    match st.inner.store.delete_by_id(&id).await {
        Ok(true) => empty(StatusCode::NO_CONTENT),
        Ok(false) => empty(StatusCode::NOT_FOUND),
        Err(e) => store_failure(e, &format!("/orders/{id}")),
    }
}

// ---------------------------------------------------------------------------
// Order creation

#[derive(Debug, Default, Deserialize)]
pub struct NewOrderRequest {
    pub customer: Option<String>,
    pub address: Option<String>,
    pub card: Option<String>,
    pub items: Option<String>,
}

#[derive(Debug)]
pub enum OrderError {
    Invalid,
    Declined(Option<String>),
    Timeout(String),
    Io(String),
    Internal(String),
    Store(String),
}

impl From<CallError> for OrderError {
    fn from(e: CallError) -> Self {
        match e {
            CallError::Timeout(m) => OrderError::Timeout(m),
            CallError::Failed(m) => OrderError::Io(m),
        }
    }
}

impl IntoResponse for OrderError {
    fn into_response(self) -> Response {
        const CONTROLLER: &str = "works.weave.socks.orders.controllers.OrdersController";
        let (status, exception, message) = match &self {
            OrderError::Invalid => (
                StatusCode::NOT_ACCEPTABLE,
                format!("{CONTROLLER}$InvalidOrderException"),
                Some("Invalid order request. Order requires customer, address, card and items.".to_string()),
            ),
            OrderError::Declined(m) => (
                StatusCode::NOT_ACCEPTABLE,
                format!("{CONTROLLER}$PaymentDeclinedException"),
                m.clone(),
            ),
            OrderError::Timeout(detail) => {
                tracing::warn!("order failed (timeout): {detail}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "java.lang.IllegalStateException".to_string(),
                    Some("Unable to create order due to timeout from one of the services.".to_string()),
                )
            }
            OrderError::Io(detail) => {
                tracing::warn!("order failed (downstream): {detail}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "java.lang.IllegalStateException".to_string(),
                    Some("Unable to create order due to unspecified IO error.".to_string()),
                )
            }
            OrderError::Internal(m) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "java.lang.IllegalStateException".to_string(),
                Some(m.clone()),
            ),
            OrderError::Store(m) => {
                tracing::error!("order failed (store): {m}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "org.springframework.dao.DataAccessResourceFailureException".to_string(),
                    Some(m.clone()),
                )
            }
        };
        spring_error(status, Some(&exception), message.as_deref(), "/orders", HAL_JSON_UTF8)
    }
}

struct PaymentRequest<'a> {
    address: &'a Address,
    card: &'a Card,
    customer: &'a Customer,
    amount: f32,
}

impl Serialize for PaymentRequest<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(4))?;
        m.serialize_entry("address", &Json(self.address, true))?;
        m.serialize_entry("card", &Json(self.card, true))?;
        m.serialize_entry("customer", &Json(self.customer, true))?;
        m.serialize_entry("amount", &self.amount)?;
        m.end()
    }
}

fn is_json(content_type: &str) -> bool {
    let mime = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    mime == "application/json" || mime.ends_with("+json")
}

async fn create_order(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream");
    if !is_json(content_type) {
        // Mirrors the Spring Data REST repository fallback for non-JSON
        // bodies; Spring renders text/* media types with their default charset.
        let mut shown = content_type.to_string();
        let lower = content_type.to_ascii_lowercase();
        if lower.starts_with("text/") && !lower.contains("charset=") {
            shown = format!("{content_type};charset=UTF-8");
        }
        let body = serde_json::json!({
            "cause": null,
            "message": format!(
                "No suitable HttpMessageConverter found to read request body into object of type class works.weave.socks.orders.entities.CustomerOrder from request with content type of {shown}!"
            ),
        });
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, HAL_JSON_UTF8)],
            body.to_string(),
        )
            .into_response();
    }
    let request: NewOrderRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => {
            return spring_error(
                StatusCode::BAD_REQUEST,
                Some("org.springframework.http.converter.HttpMessageNotReadableException"),
                Some(&format!("Could not read document: {e}")),
                "/orders",
                HAL_JSON_UTF8,
            )
        }
    };
    match place_order(&st.inner.store, &st.inner.downstream, request).await {
        Ok(order) => hal(StatusCode::CREATED, &OrderJson::plain(&order)),
        Err(e) => e.into_response(),
    }
}

/// The order flow of `OrdersController.newOrder`.
pub async fn place_order(
    store: &Store,
    downstream: &Downstream,
    request: NewOrderRequest,
) -> Result<CustomerOrder, OrderError> {
    let (Some(customer_url), Some(address_url), Some(card_url), Some(items_url)) =
        (request.customer, request.address, request.card, request.items)
    else {
        return Err(OrderError::Invalid);
    };

    let (items, address, card, customer) = tokio::join!(
        downstream.get_json(&items_url, APPLICATION_JSON),
        downstream.get_json(&address_url, HAL_JSON),
        downstream.get_json(&card_url, HAL_JSON),
        downstream.get_json(&customer_url, HAL_JSON),
    );
    // Same order in which Java waits on its futures.
    let items: Vec<Item> = match items? {
        Value::Array(list) => list.iter().map(Item::from_json).collect(),
        other => return Err(OrderError::Io(format!("{items_url}: expected item list, got {other}"))),
    };
    let address = Address::from_json(&address?);
    let card = Card::from_json(&card?);
    let customer_json = customer?;
    let customer = Customer::from_json(&customer_json);

    let amount = calculate_total(&items);
    tracing::info!(amount, "Sending payment request");
    let payment = downstream
        .post_json(
            &downstream.payment_url,
            &PaymentRequest { address: &address, card: &card, customer: &customer, amount },
        )
        .await?;
    tracing::info!(response = ?payment, "Received payment response");
    let Some(payment) = payment else {
        return Err(OrderError::Declined(Some("Unable to parse authorisation packet".to_string())));
    };
    let authorised = match payment.get("authorised") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    };
    if !authorised {
        let message = payment.get("message").and_then(Value::as_str).map(str::to_string);
        return Err(OrderError::Declined(message));
    }

    let href = customer_json
        .pointer("/_links/self/href")
        .and_then(Value::as_str)
        .unwrap_or("null");
    let customer_id = parse_id(href)
        .ok_or_else(|| OrderError::Internal(format!("Could not parse user ID from: {href}")))?;

    let shipment = Shipment::new(customer_id.clone());
    let shipment = downstream
        .post_json(&downstream.shipping_url, &Json(&shipment, true))
        .await?
        .map(|v| Shipment::from_json(&v));

    let mut order = CustomerOrder {
        id: None,
        customer_id: Some(customer_id),
        customer: Some(customer),
        address: Some(address),
        card: Some(card),
        items: Some(items),
        shipment,
        date: Some(chrono::Utc::now().timestamp_millis()),
        total: amount,
    };
    store
        .insert(&mut order)
        .await
        .map_err(|e| OrderError::Store(e.to_string()))?;
    tracing::debug!(id = ?order.id, "Saved order");
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pageable_like_spring() {
        let p = PageRequest::parse(Some("page=2&size=5&sort=date,desc"));
        assert_eq!(p, PageRequest { page: 2, size: 5, sort: vec![("date".into(), false)] });
        assert_eq!(p.sort_query(), "&sort=date,desc");
        let p = PageRequest::parse(Some("page=-1&size=0&sort=date"));
        assert_eq!((p.page, p.size), (0, DEFAULT_PAGE_SIZE));
        assert_eq!(p.sort_query(), "&sort=date,asc");
        let p = PageRequest::parse(Some("size=5000&page=x&sort=date,total,desc&sort=customerId"));
        assert_eq!((p.page, p.size), (0, MAX_PAGE_SIZE));
        assert_eq!(p.sort_query(), "&sort=date,total,desc&sort=customerId,asc");
    }

    #[test]
    fn base_url_from_headers() {
        let mut h = HeaderMap::new();
        h.insert("host", "orders".parse().unwrap());
        assert_eq!(base_url(&h), "http://orders");
        h.insert("x-forwarded-host", "shop.example, proxy".parse().unwrap());
        h.insert("x-forwarded-proto", "https".parse().unwrap());
        assert_eq!(base_url(&h), "https://shop.example");
    }
}
