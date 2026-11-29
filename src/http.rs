//! HTTP routes, reproducing the Spring Data REST + controller surface of the
//! Java service.

use axum::{
    Router,
    body::Bytes,
    extract::{FromRef, Path, RawQuery, State},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::{
    AppState, HAL_JSON, JSON_UTF8,
    error::ApiError,
    json::to_jackson_pretty,
    metrics::{self, Metrics},
    model::CustomerOrder,
    orders::{NewOrder, OrderService},
    store::SortField,
    views::{Href, OrderView, health_date},
};

/// Spring Data REST defaults.
const DEFAULT_PAGE_SIZE: u64 = 20;
const MAX_PAGE_SIZE: u64 = 1000;

/// Properties of `CustomerOrder` that may be used for sorting.
const SORTABLE: &[&str] = &[
    "id",
    "customerId",
    "customer",
    "address",
    "card",
    "items",
    "shipment",
    "date",
    "total",
];

impl FromRef<AppState> for Metrics {
    fn from_ref(s: &AppState) -> Self {
        s.metrics.clone()
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(root))
        .route("/orders", get(list_orders).post(new_order))
        .route("/orders/search", get(search_links))
        .route("/orders/search/customerId", get(search_by_customer))
        .route("/orders/{id}", get(get_order).delete(delete_order))
        .route("/health", get(health))
        .route("/metrics", get(metrics::handler))
        .route_layer(middleware::from_fn_with_state(
            state.metrics.clone(),
            metrics::track,
        ))
        .with_state(state)
}

fn hal<T: Serialize + ?Sized>(status: StatusCode, body: &T) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, HAL_JSON)],
        to_jackson_pretty(body),
    )
        .into_response()
}

fn internal(e: impl std::fmt::Display, path: &str) -> Response {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "org.springframework.dao.DataAccessResourceFailureException",
        e.to_string(),
    )
    .into_response_for(path)
}

/// Base URL for links, honouring `X-Forwarded-*` like Spring HATEOAS.
pub fn base_url(headers: &HeaderMap) -> String {
    let h = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let proto = h("x-forwarded-proto").unwrap_or_else(|| "http".to_string());
    let mut host = h("x-forwarded-host")
        .or_else(|| h("host"))
        .unwrap_or_else(|| "localhost".to_string());
    if let Some(port) = h("x-forwarded-port") {
        let default = (proto == "http" && port == "80") || (proto == "https" && port == "443");
        if !host.contains(':') && !default {
            host = format!("{host}:{port}");
        }
    }
    format!("{proto}://{host}")
}

fn query_pairs(q: &Option<String>) -> Vec<(String, String)> {
    q.as_deref()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default()
}

/// Parse Spring `sort` parameters (`sort=date,desc&sort=total`).
pub fn parse_sort(pairs: &[(String, String)]) -> Vec<SortField> {
    let mut out = Vec::new();
    for (_, v) in pairs.iter().filter(|(k, _)| k == "sort") {
        let mut parts: Vec<&str> = v.split(',').map(str::trim).collect();
        let ascending = match parts.last().map(|s| s.to_ascii_lowercase()) {
            Some(d) if d == "desc" => {
                parts.pop();
                false
            }
            Some(d) if d == "asc" => {
                parts.pop();
                true
            }
            _ => true,
        };
        for p in parts.into_iter().filter(|p| !p.is_empty()) {
            let root = p.split('.').next().unwrap_or_default();
            let valid = p
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
            if valid && SORTABLE.contains(&root) {
                out.push(SortField {
                    property: p.to_string(),
                    ascending,
                });
            }
        }
    }
    out
}

/// Render a sort back into query parameters, like Spring HATEOAS.
fn sort_query(sort: &[SortField]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < sort.len() {
        let asc = sort[i].ascending;
        let mut props = Vec::new();
        while i < sort.len() && sort[i].ascending == asc {
            props.push(sort[i].property.as_str());
            i += 1;
        }
        out.push_str(&format!(
            "&sort={},{}",
            props.join(","),
            if asc { "asc" } else { "desc" }
        ));
    }
    out
}

fn link(href: impl Into<String>) -> Value {
    serde_json::to_value(Href::new(href)).expect("serialisable")
}

fn templated(href: impl Into<String>) -> Value {
    serde_json::to_value(Href::templated(href)).expect("serialisable")
}

async fn root(headers: HeaderMap) -> Response {
    let base = base_url(&headers);
    hal(
        StatusCode::OK,
        &json!({ "_links": {
            "customerOrders": templated(format!("{base}/orders{{?page,size,sort}}")),
            "profile": link(format!("{base}/profile")),
        }}),
    )
}

async fn search_links(headers: HeaderMap) -> Response {
    let base = base_url(&headers);
    hal(
        StatusCode::OK,
        &json!({ "_links": {
            "findByCustomerId": templated(format!("{base}/orders/search/customerId{{?custId}}")),
            "self": link(format!("{base}/orders/search")),
        }}),
    )
}

#[derive(Serialize)]
struct Embedded<'a> {
    #[serde(rename = "customerOrders")]
    customer_orders: Vec<OrderView<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PageMeta {
    size: u64,
    total_elements: u64,
    total_pages: u64,
    number: u64,
}

#[derive(Serialize)]
struct CollectionBody<'a> {
    #[serde(rename = "_embedded")]
    embedded: Embedded<'a>,
    #[serde(rename = "_links")]
    links: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<PageMeta>,
}

fn embed<'a>(orders: &'a [CustomerOrder], base: &str) -> Embedded<'a> {
    Embedded {
        customer_orders: orders
            .iter()
            .map(|o| OrderView::resource(o, base))
            .collect(),
    }
}

/// `GET /orders` — paged collection resource.
async fn list_orders(
    State(s): State<AppState>,
    headers: HeaderMap,
    RawQuery(q): RawQuery,
) -> Response {
    let pairs = query_pairs(&q);
    let param = |name: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.trim().parse::<i64>().ok())
    };
    let page = param("page").filter(|p| *p > 0).unwrap_or(0) as u64;
    let size = param("size")
        .filter(|s| *s >= 1)
        .map(|s| (s as u64).min(MAX_PAGE_SIZE))
        .unwrap_or(DEFAULT_PAGE_SIZE);
    let sort = parse_sort(&pairs);

    let (orders, total) = match s.store.find_page(page, size, &sort).await {
        Ok(r) => r,
        Err(e) => return internal(e, "/orders"),
    };

    let base = base_url(&headers);
    let total_pages = total.div_ceil(size);
    let has_prev = page > 0;
    let has_next = page + 1 < total_pages;
    let sq = sort_query(&sort);
    let page_link = |n: u64| link(format!("{base}/orders?page={n}&size={size}{sq}"));

    let mut links = Map::new();
    if has_prev || has_next {
        links.insert("first".into(), page_link(0));
    }
    if has_prev {
        links.insert("prev".into(), page_link(page - 1));
    }
    links.insert("self".into(), link(format!("{base}/orders")));
    if has_next {
        links.insert("next".into(), page_link(page + 1));
    }
    if has_prev || has_next {
        links.insert("last".into(), page_link(total_pages.saturating_sub(1)));
    }
    links.insert("profile".into(), link(format!("{base}/profile/orders")));
    links.insert("search".into(), link(format!("{base}/orders/search")));

    hal(
        StatusCode::OK,
        &CollectionBody {
            embedded: embed(&orders, &base),
            links,
            page: Some(PageMeta {
                size,
                total_elements: total,
                total_pages,
                number: page,
            }),
        },
    )
}

/// `GET /orders/search/customerId?custId=..&sort=date` — used by the front-end.
async fn search_by_customer(
    State(s): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    RawQuery(q): RawQuery,
) -> Response {
    let pairs = query_pairs(&q);
    let cust_id = pairs
        .iter()
        .find(|(k, _)| k == "custId")
        .map(|(_, v)| v.as_str());
    let sort = parse_sort(&pairs);
    let orders = match s.store.find_by_customer_id(cust_id, &sort).await {
        Ok(o) => o,
        Err(e) => return internal(e, uri.path()),
    };
    let base = base_url(&headers);
    let self_href = match uri.query() {
        Some(q) if !q.is_empty() => format!("{base}{}?{q}", uri.path()),
        _ => format!("{base}{}", uri.path()),
    };
    let mut links = Map::new();
    links.insert("self".into(), link(self_href));
    hal(
        StatusCode::OK,
        &CollectionBody {
            embedded: embed(&orders, &base),
            links,
            page: None,
        },
    )
}

/// `GET /orders/{id}` — item resource, 404 with an empty body when missing.
async fn get_order(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match s.store.find_by_id(&id).await {
        Ok(Some(o)) => hal(
            StatusCode::OK,
            &OrderView::resource(&o, &base_url(&headers)),
        ),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => internal(e, &format!("/orders/{id}")),
    }
}

/// `DELETE /orders/{id}` — exposed by Spring Data REST; 204 or 404.
async fn delete_order(State(s): State<AppState>, Path(id): Path<String>) -> Response {
    match s.store.delete_by_id(&id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => internal(e, &format!("/orders/{id}")),
    }
}

fn is_json(ct: &str) -> bool {
    let essence = ct
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    essence == "application/json"
        || (essence.starts_with("application/") && essence.ends_with("+json"))
}

/// `POST /orders` — create an order from customer/address/card/items links.
async fn new_order(State(s): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream");
    if !is_json(ct) {
        let body = json!({
            "cause": null,
            "message": format!("No suitable HttpMessageConverter found to read request body into object of type class works.weave.socks.orders.entities.CustomerOrder from request with content type of {ct}!"),
        });
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, HAL_JSON)],
            serde_json::to_vec(&body).unwrap_or_default(),
        )
            .into_response();
    }
    let req: NewOrder = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return ApiError::not_readable(e).into_response(),
    };
    let svc = OrderService {
        client: &s.http,
        store: &s.store,
        payment_url: &s.config.payment_url,
        shipping_url: &s.config.shipping_url,
        timeout: s.config.http_timeout,
    };
    match svc.create(req).await {
        Ok(order) => hal(StatusCode::CREATED, &OrderView::entity(&order)),
        Err(e) => e.into_response(),
    }
}

#[derive(Serialize)]
struct HealthCheck {
    service: &'static str,
    status: &'static str,
    date: String,
}

/// `GET /health` — `{"health":[{service,status,date}, ...]}` like `HealthCheckController`.
async fn health(State(s): State<AppState>) -> Response {
    let date = health_date(chrono::Utc::now());
    let db_status = match s.store.ping().await {
        Ok(()) => "OK",
        Err(e) => {
            tracing::warn!(error = %e, "database health check failed");
            "err"
        }
    };
    let body = json!({ "health": [
        HealthCheck { service: "orders", status: "OK", date: date.clone() },
        HealthCheck { service: "orders-db", status: db_status, date },
    ]});
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, JSON_UTF8)],
        serde_json::to_vec(&body).unwrap_or_default(),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(q: &str) -> Vec<(String, String)> {
        query_pairs(&Some(q.to_string()))
    }

    #[test]
    fn sort_parsing_and_rendering() {
        let s = parse_sort(&pairs("sort=date"));
        assert_eq!(
            s,
            vec![SortField {
                property: "date".into(),
                ascending: true
            }]
        );
        assert_eq!(sort_query(&s), "&sort=date,asc");
        let s = parse_sort(&pairs("sort=date,DESC&sort=total&sort=bogus&sort=$where"));
        assert_eq!(s.len(), 2);
        assert!(!s[0].ascending);
        assert_eq!(sort_query(&s), "&sort=date,desc&sort=total,asc");
        let s = parse_sort(&pairs("sort=date,total,desc&sort=customer.username"));
        assert_eq!(
            sort_query(&s),
            "&sort=date,total,desc&sort=customer.username,asc"
        );
        assert!(parse_sort(&pairs("sort=")).is_empty());
    }

    #[test]
    fn base_url_from_headers() {
        let mut h = HeaderMap::new();
        assert_eq!(base_url(&h), "http://localhost");
        h.insert("host", "orders".parse().unwrap());
        assert_eq!(base_url(&h), "http://orders");
        h.insert("x-forwarded-host", "foo.example:8443".parse().unwrap());
        h.insert("x-forwarded-proto", "https".parse().unwrap());
        assert_eq!(base_url(&h), "https://foo.example:8443");
        let mut h = HeaderMap::new();
        h.insert("host", "orders".parse().unwrap());
        h.insert("x-forwarded-port", "8080".parse().unwrap());
        assert_eq!(base_url(&h), "http://orders:8080");
    }

    #[test]
    fn json_content_types() {
        assert!(is_json("application/json"));
        assert!(is_json("application/json; charset=UTF-8"));
        assert!(is_json("application/hal+json"));
        assert!(!is_json("application/x-www-form-urlencoded"));
        assert!(!is_json("text/plain"));
    }
}
