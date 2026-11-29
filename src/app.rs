//! HTTP API: the Spring Data REST repository endpoints, the custom
//! `POST /orders` controller, `/health` and `/metrics`.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::{Body, Bytes},
    extract::{OriginalUri, Path, RawQuery, State},
    http::{header, HeaderMap, Method, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use chrono::Utc;
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, oid::ObjectId, Bson, Document},
    options::{ClientOptions, FindOptions, ServerAddress},
    Client, Collection, Database,
};
use serde_json::{json, Map, Value};

use crate::config::Config;
use crate::json::{f32_value, to_jackson_pretty};
use crate::metrics::{self, Metrics};
use crate::model::{Address, Card, Customer, CustomerOrder, Item, Shipment, COLLECTION};

const HAL_JSON: &str = "application/hal+json;charset=UTF-8";
const APP_JSON: &str = "application/json;charset=UTF-8";
const INVALID_ORDER: &str =
    "works.weave.socks.orders.controllers.OrdersController$InvalidOrderException";
const PAYMENT_DECLINED: &str =
    "works.weave.socks.orders.controllers.OrdersController$PaymentDeclinedException";
const NOT_READABLE: &str = "org.springframework.http.converter.HttpMessageNotReadableException";
const ILLEGAL_STATE: &str = "java.lang.IllegalStateException";
const MSG_TIMEOUT: &str = "Unable to create order due to timeout from one of the services.";
const MSG_IO: &str = "Unable to create order due to unspecified IO error.";

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<Config>,
    pub http: reqwest::Client,
    pub db: Database,
    pub orders: Collection<Document>,
    pub metrics: Metrics,
}

impl AppState {
    /// Builds the state. The MongoDB client connects lazily, so this never
    /// blocks on the database.
    pub fn new(cfg: Config) -> anyhow_like::Result<AppState> {
        let mut opts = ClientOptions::default();
        opts.hosts = vec![ServerAddress::Tcp {
            host: cfg.db_host.clone(),
            port: Some(cfg.db_port),
        }];
        opts.server_selection_timeout = Some(cfg.db_timeout);
        opts.app_name = Some("orders".into());
        let client = Client::with_options(opts).map_err(|e| e.to_string())?;
        let db = client.database(&cfg.db_name);
        let orders = db.collection::<Document>(COLLECTION);

        let mut builder = reqwest::Client::builder()
            .timeout(cfg.http_timeout)
            .pool_max_idle_per_host(64)
            .user_agent("orders-rs");
        match &cfg.proxy {
            Some((host, port)) => {
                let proxy = reqwest::Proxy::http(format!("http://{host}:{port}"))
                    .map_err(|e| e.to_string())?;
                builder = builder.proxy(proxy);
            }
            None => builder = builder.no_proxy(),
        }
        let http = builder.build().map_err(|e| e.to_string())?;
        Ok(AppState {
            cfg: Arc::new(cfg),
            http,
            db,
            orders,
            metrics: Metrics::new(),
        })
    }
}

/// Tiny error alias so the crate does not need `anyhow`.
pub mod anyhow_like {
    pub type Result<T> = std::result::Result<T, String>;
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(root))
        .route("/profile", get(profile))
        .route("/profile/orders", get(profile_orders))
        .route("/orders", get(list_orders).post(new_order))
        .route("/orders/search", get(search_index))
        .route("/orders/search/customerId", get(search_by_customer))
        .route("/orders/{id}", get(get_order).delete(delete_order))
        .route("/health", get(health))
        .route("/metrics", get(metrics::handler))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            metrics::track,
        ))
        .method_not_allowed_fallback(method_not_allowed)
        .fallback(not_found)
        .with_state(state)
}

// ---------------------------------------------------------------- helpers

fn hal(status: StatusCode, v: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, HAL_JSON)],
        to_jackson_pretty(v),
    )
        .into_response()
}

fn reason(status: StatusCode) -> &'static str {
    status.canonical_reason().unwrap_or("")
}

/// Spring Boot's default error body (`BasicErrorController`).
pub fn spring_error(
    status: StatusCode,
    exception: Option<&str>,
    message: &str,
    path: &str,
) -> Response {
    let mut m = Map::new();
    m.insert("timestamp".into(), json!(Utc::now().timestamp_millis()));
    m.insert("status".into(), json!(status.as_u16()));
    m.insert("error".into(), json!(reason(status)));
    if let Some(e) = exception {
        m.insert("exception".into(), json!(e));
    }
    m.insert("message".into(), json!(message));
    m.insert("path".into(), json!(path));
    (
        status,
        [(header::CONTENT_TYPE, HAL_JSON)],
        Value::Object(m).to_string(),
    )
        .into_response()
}

fn empty(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_LENGTH, "0")
        .body(Body::empty())
        .unwrap_or_else(|_| status.into_response())
}

/// Base URL for HAL links, derived like Spring HATEOAS from the
/// `X-Forwarded-*` / `Host` request headers.
pub fn base_url(headers: &HeaderMap) -> String {
    let first = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let proto = first("x-forwarded-proto").unwrap_or_else(|| "http".into());
    let mut host = first("x-forwarded-host")
        .or_else(|| first("host"))
        .unwrap_or_else(|| "localhost".into());
    if let Some(port) = first("x-forwarded-port") {
        if let Some((h, _)) = host.rsplit_once(':') {
            if !h.ends_with(']') || host.ends_with(']') {
                host = h.to_string();
            }
        }
        let default = (proto == "http" && port == "80") || (proto == "https" && port == "443");
        if !default {
            host = format!("{host}:{port}");
        }
    }
    format!("{proto}://{host}")
}

fn query_pairs(raw: &Option<String>) -> Vec<(String, String)> {
    raw.as_deref()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default()
}

/// Filter for a repository id: ObjectId when convertible, otherwise string.
fn id_filter(id: &str) -> Document {
    match ObjectId::parse_str(id) {
        Ok(oid) if id.len() == 24 => doc! {"_id": oid},
        _ => doc! {"_id": id},
    }
}

/// `[\w-]+$` — the customer id is the trailing path segment of its URL.
pub fn parse_id(href: &str) -> Option<String> {
    let tail: String = href
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if tail.is_empty() {
        None
    } else {
        Some(tail)
    }
}

/// Java: `amount = 0F; amount += sum(quantity * unitPrice) (as double); amount += 4.99F`.
pub fn calculate_total(items: &[Item]) -> f32 {
    let sum: f64 = items
        .iter()
        .map(|i| (i.quantity as f32 * i.unit_price) as f64)
        .sum();
    let amount = (0f32 as f64 + sum) as f32;
    amount + 4.99f32
}

#[derive(Debug, Clone, PartialEq)]
pub struct SortOrder {
    pub property: String,
    pub ascending: bool,
}

/// Spring Data `sort=prop[,prop...][,asc|desc]` parameters.
pub fn parse_sort(values: &[&str]) -> Vec<SortOrder> {
    let mut out = Vec::new();
    for v in values {
        let mut parts: Vec<&str> = v.split(',').map(str::trim).collect();
        let mut ascending = true;
        if let Some(last) = parts.last() {
            if last.eq_ignore_ascii_case("desc") {
                ascending = false;
                parts.pop();
            } else if last.eq_ignore_ascii_case("asc") {
                parts.pop();
            }
        }
        for p in parts.into_iter().filter(|p| !p.is_empty()) {
            out.push(SortOrder {
                property: p.to_string(),
                ascending,
            });
        }
    }
    out
}

fn sort_doc(orders: &[SortOrder]) -> Option<Document> {
    if orders.is_empty() {
        return None;
    }
    let mut d = Document::new();
    for o in orders {
        let field = if o.property == "id" {
            "_id".to_string()
        } else {
            o.property.clone()
        };
        d.insert(field, if o.ascending { 1 } else { -1 });
    }
    Some(d)
}

fn db_error(e: impl std::fmt::Display, path: &str) -> Response {
    tracing::error!("database error: {e}");
    spring_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        Some("org.springframework.dao.DataAccessResourceFailureException"),
        &e.to_string(),
        path,
    )
}

// ------------------------------------------------------- static HAL docs

async fn root(headers: HeaderMap) -> Response {
    let b = base_url(&headers);
    hal(
        StatusCode::OK,
        &json!({"_links": {
            "customerOrders": {"href": format!("{b}/orders{{?page,size,sort}}"), "templated": true},
            "profile": {"href": format!("{b}/profile")}
        }}),
    )
}

async fn profile(headers: HeaderMap) -> Response {
    let b = base_url(&headers);
    hal(
        StatusCode::OK,
        &json!({"_links": {
            "self": {"href": format!("{b}/profile")},
            "customerOrders": {"href": format!("{b}/profile/orders")}
        }}),
    )
}

async fn profile_orders(headers: HeaderMap) -> Response {
    let b = base_url(&headers);
    let sem = |n: &str| json!({"name": n, "type": "SEMANTIC"});
    let doc_sem = |n: &str, d: &str| json!({"name": n, "doc": {"value": d, "format": "TEXT"}, "type": "SEMANTIC"});
    let v = json!({"alps": {"version": "1.0", "descriptors": [
        {"id": "order-representation", "href": format!("{b}/profile/orders"), "descriptors": [
            sem("customerId"), sem("customer"), sem("address"), sem("card"),
            sem("items"), sem("shipment"), sem("date"), sem("total")
        ]},
        {"id": "create-customerOrders", "name": "customerOrders", "type": "UNSAFE", "rt": "#order-representation"},
        {"id": "get-customerOrders", "name": "customerOrders", "type": "SAFE", "rt": "#order-representation", "descriptors": [
            doc_sem("page", "The page to return."),
            doc_sem("size", "The size of the page to return."),
            doc_sem("sort", "The sorting criteria to use to calculate the content of the page.")
        ]},
        {"id": "get-order", "name": "order", "type": "SAFE", "rt": "#order-representation"},
        {"id": "update-order", "name": "order", "type": "IDEMPOTENT", "rt": "#order-representation"},
        {"id": "delete-order", "name": "order", "type": "IDEMPOTENT", "rt": "#order-representation"},
        {"id": "patch-order", "name": "order", "type": "UNSAFE", "rt": "#order-representation"},
        {"name": "findByCustomerId", "type": "SAFE", "descriptors": [sem("custId")]}
    ]}});
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/alps+json;charset=UTF-8")],
        to_jackson_pretty(&v),
    )
        .into_response()
}

async fn search_index(headers: HeaderMap) -> Response {
    let b = base_url(&headers);
    hal(
        StatusCode::OK,
        &json!({"_links": {
            "findByCustomerId": {"href": format!("{b}/orders/search/customerId{{?custId}}"), "templated": true},
            "self": {"href": format!("{b}/orders/search")}
        }}),
    )
}

// ------------------------------------------------------ repository reads

async fn list_orders(
    State(st): State<AppState>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let b = base_url(&headers);
    let q = query_pairs(&raw);
    let param = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let page = param("page")
        .and_then(|p| p.trim().parse::<i64>().ok())
        .filter(|p| *p >= 0)
        .unwrap_or(0);
    let size = param("size")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|s| *s > 0)
        .map(|s| s.min(1000))
        .unwrap_or(20);
    let sorts: Vec<&str> = q
        .iter()
        .filter(|(k, _)| k == "sort")
        .map(|(_, v)| v.as_str())
        .collect();
    let sort = parse_sort(&sorts);

    let total = match st.orders.count_documents(doc! {}).await {
        Ok(n) => n as i64,
        Err(e) => return db_error(e, "/orders"),
    };
    let opts = FindOptions::builder()
        .sort(sort_doc(&sort))
        .skip(Some((page * size) as u64))
        .limit(Some(size))
        .build();
    let docs: Vec<Document> = match st.orders.find(doc! {}).with_options(opts).await {
        Ok(c) => match c.try_collect().await {
            Ok(d) => d,
            Err(e) => return db_error(e, "/orders"),
        },
        Err(e) => return db_error(e, "/orders"),
    };
    let embedded: Vec<Value> = docs
        .iter()
        .map(|d| CustomerOrder::from_bson(d).to_hal(&b))
        .collect();

    let total_pages = if total == 0 {
        0
    } else {
        (total + size - 1) / size
    };
    let sort_qs: String = sort
        .iter()
        .map(|o| {
            format!(
                "&sort={},{}",
                o.property,
                if o.ascending { "asc" } else { "desc" }
            )
        })
        .collect();
    let page_link = |n: i64| json!({"href": format!("{b}/orders?page={n}&size={size}{sort_qs}")});
    let has_prev = page > 0;
    let has_next = page + 1 < total_pages;
    let mut links = Map::new();
    if has_prev || has_next {
        links.insert("first".into(), page_link(0));
    }
    if has_prev {
        links.insert("prev".into(), page_link(page - 1));
    }
    links.insert("self".into(), json!({"href": format!("{b}/orders")}));
    if has_next {
        links.insert("next".into(), page_link(page + 1));
    }
    if has_prev || has_next {
        links.insert("last".into(), page_link((total_pages - 1).max(0)));
    }
    links.insert(
        "profile".into(),
        json!({"href": format!("{b}/profile/orders")}),
    );
    links.insert(
        "search".into(),
        json!({"href": format!("{b}/orders/search")}),
    );

    hal(
        StatusCode::OK,
        &json!({
            "_embedded": {"customerOrders": embedded},
            "_links": links,
            "page": {"size": size, "totalElements": total, "totalPages": total_pages, "number": page}
        }),
    )
}

/// `findByCustomerId(custId)` returns a `List`, so Spring Data REST ignores
/// paging and sorting parameters (results come back in natural order).
async fn search_by_customer(
    State(st): State<AppState>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let b = base_url(&headers);
    let q = query_pairs(&raw);
    let cust = q
        .iter()
        .find(|(k, _)| k == "custId")
        .map(|(_, v)| v.clone());
    let filter = match cust {
        Some(c) => doc! {"customerId": c},
        None => doc! {"customerId": Bson::Null},
    };
    let docs: Vec<Document> = match st.orders.find(filter).await {
        Ok(c) => match c.try_collect().await {
            Ok(d) => d,
            Err(e) => return db_error(e, "/orders/search/customerId"),
        },
        Err(e) => return db_error(e, "/orders/search/customerId"),
    };
    let embedded: Vec<Value> = docs
        .iter()
        .map(|d| CustomerOrder::from_bson(d).to_hal(&b))
        .collect();
    let self_href = match raw.as_deref() {
        Some(r) if !r.is_empty() => format!("{b}/orders/search/customerId?{r}"),
        _ => format!("{b}/orders/search/customerId"),
    };
    hal(
        StatusCode::OK,
        &json!({
            "_embedded": {"customerOrders": embedded},
            "_links": {"self": {"href": self_href}}
        }),
    )
}

async fn get_order(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match st.orders.find_one(id_filter(&id)).await {
        Ok(Some(d)) => hal(
            StatusCode::OK,
            &CustomerOrder::from_bson(&d).to_hal(&base_url(&headers)),
        ),
        Ok(None) => empty(StatusCode::NOT_FOUND),
        Err(e) => db_error(e, &format!("/orders/{id}")),
    }
}

async fn delete_order(State(st): State<AppState>, Path(id): Path<String>) -> Response {
    match st.orders.delete_one(id_filter(&id)).await {
        Ok(r) if r.deleted_count > 0 => empty(StatusCode::NO_CONTENT),
        Ok(_) => empty(StatusCode::NOT_FOUND),
        Err(e) => db_error(e, &format!("/orders/{id}")),
    }
}

// ------------------------------------------------------------ new order

#[derive(Debug)]
enum FetchError {
    Timeout,
    Io(String),
}

impl FetchError {
    fn from_reqwest(e: reqwest::Error) -> FetchError {
        if e.is_timeout() {
            FetchError::Timeout
        } else {
            FetchError::Io(e.to_string())
        }
    }

    fn into_response(self, path: &str) -> Response {
        let msg = match &self {
            FetchError::Timeout => MSG_TIMEOUT,
            FetchError::Io(detail) => {
                tracing::warn!("downstream call failed: {detail}");
                MSG_IO
            }
        };
        spring_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            Some(ILLEGAL_STATE),
            msg,
            path,
        )
    }
}

async fn read_json(resp: reqwest::Response) -> Result<Value, FetchError> {
    let status = resp.status();
    let url = resp.url().to_string();
    let body = resp.bytes().await.map_err(FetchError::from_reqwest)?;
    if !status.is_success() {
        return Err(FetchError::Io(format!("{url} returned {status}")));
    }
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&body).map_err(|e| FetchError::Io(format!("{url}: {e}")))
}

async fn fetch(http: &reqwest::Client, url: &str, accept: &str) -> Result<Value, FetchError> {
    let resp = http
        .get(url)
        .header(header::ACCEPT, accept)
        .send()
        .await
        .map_err(FetchError::from_reqwest)?;
    read_json(resp).await
}

async fn post_json(http: &reqwest::Client, url: &str, body: &Value) -> Result<Value, FetchError> {
    let resp = http
        .post(url)
        .header(header::ACCEPT, "application/json")
        .json(body)
        .send()
        .await
        .map_err(FetchError::from_reqwest)?;
    read_json(resp).await
}

fn not_readable(detail: &str) -> Response {
    spring_error(
        StatusCode::BAD_REQUEST,
        Some(NOT_READABLE),
        &format!("Could not read document: {detail}"),
        "/orders",
    )
}

/// Extract an optional URI field of `NewOrderResource`.
fn uri_field(body: &Value, key: &str) -> Result<Option<String>, String> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            if s.chars().any(|c| c.is_whitespace() || c == '"' || c == '<' || c == '>') {
                return Err(format!(
                    "Can not deserialize value of type java.net.URI from String \"{s}\": not a valid textual representation (through reference chain: works.weave.socks.orders.resources.NewOrderResource[\"{key}\"])"
                ));
            }
            Ok(Some(s.clone()))
        }
        Some(other) => Err(format!(
            "Can not deserialize instance of java.net.URI out of {} token (through reference chain: works.weave.socks.orders.resources.NewOrderResource[\"{key}\"])",
            match other {
                Value::Array(_) => "START_ARRAY",
                Value::Object(_) => "START_OBJECT",
                _ => "VALUE",
            }
        )),
    }
}

async fn new_order(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    const PATH: &str = "/orders";
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mime = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime != "application/json" && !mime.ends_with("+json") {
        let shown = if ct.is_empty() {
            "application/octet-stream".to_string()
        } else if ct.to_ascii_lowercase().contains("charset") {
            ct.to_string()
        } else {
            // Spring reports the request charset (ISO-8859-1 default is shown as UTF-8).
            format!("{ct};charset=UTF-8")
        };
        let v = json!({"cause": null, "message": format!("No suitable HttpMessageConverter found to read request body into object of type class works.weave.socks.orders.entities.CustomerOrder from request with content type of {shown}!")});
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, HAL_JSON)],
            v.to_string(),
        )
            .into_response();
    }
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v @ Value::Object(_)) => v,
        Ok(Value::Null) | Err(_) if body.iter().all(|b| b.is_ascii_whitespace()) => {
            return not_readable("No content to map due to end-of-input");
        }
        Ok(_) => {
            return not_readable(
                "Can not deserialize instance of works.weave.socks.orders.resources.NewOrderResource out of non-object token",
            )
        }
        Err(e) => return not_readable(&e.to_string()),
    };
    let fields = (|| -> Result<_, String> {
        Ok((
            uri_field(&req, "customer")?,
            uri_field(&req, "address")?,
            uri_field(&req, "card")?,
            uri_field(&req, "items")?,
        ))
    })();
    let (customer_url, address_url, card_url, items_url) = match fields {
        Ok((Some(c), Some(a), Some(k), Some(i))) => (c, a, k, i),
        Ok(_) => {
            return spring_error(
                StatusCode::NOT_ACCEPTABLE,
                Some(INVALID_ORDER),
                "Invalid order request. Order requires customer, address, card and items.",
                PATH,
            )
        }
        Err(detail) => return not_readable(&detail),
    };

    let http = &st.http;
    let hal_accept = "application/hal+json";
    let (address, customer, card, items) = tokio::join!(
        fetch(http, &address_url, hal_accept),
        fetch(http, &customer_url, hal_accept),
        fetch(http, &card_url, hal_accept),
        fetch(http, &items_url, "application/json"),
    );
    // Same evaluation order as the Java controller.
    let items = match items {
        Ok(Value::Array(a)) => a.iter().map(Item::from_json).collect::<Vec<_>>(),
        Ok(Value::Null) => vec![],
        Ok(_) => return FetchError::Io("items is not a JSON array".into()).into_response(PATH),
        Err(e) => return e.into_response(PATH),
    };
    let amount = calculate_total(&items);
    let address = match address {
        Ok(v) => v,
        Err(e) => return e.into_response(PATH),
    };
    let card = match card {
        Ok(v) => v,
        Err(e) => return e.into_response(PATH),
    };
    let customer = match customer {
        Ok(v) => v,
        Err(e) => return e.into_response(PATH),
    };
    // Resource<T>.getContent(): Jackson's HAL module drops the `id` and `_links`.
    let mut address = Address::from_json(&address);
    address.id = None;
    let mut card = Card::from_json(&card);
    card.id = None;
    let customer_self = customer
        .pointer("/_links/self/href")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let mut customer = Customer::from_json(&customer);
    customer.id = None;

    let payment_req = json!({
        "address": address.to_json(true),
        "card": card.to_json(true),
        "customer": customer.to_json(true),
        "amount": f32_value(amount),
    });
    tracing::info!("Sending payment request: {payment_req}");
    let payment = match post_json(http, &st.cfg.payment_url, &payment_req).await {
        Ok(v) => v,
        Err(e) => return e.into_response(PATH),
    };
    tracing::info!("Received payment response: {payment}");
    let declined = |msg: &str| {
        spring_error(
            StatusCode::NOT_ACCEPTABLE,
            Some(PAYMENT_DECLINED),
            msg,
            PATH,
        )
    };
    let Value::Object(payment) = payment else {
        return declined("Unable to parse authorisation packet");
    };
    if payment.get("authorised").and_then(Value::as_bool) != Some(true) {
        let msg = payment
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("No message available");
        return declined(msg);
    }

    let Some(href) = customer_self else {
        return spring_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            Some("java.lang.NullPointerException"),
            "No message available",
            PATH,
        );
    };
    let Some(customer_id) = parse_id(&href) else {
        return spring_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            Some(ILLEGAL_STATE),
            &format!("Could not parse user ID from: {href}"),
            PATH,
        );
    };

    let shipment_req = Shipment {
        id: Some(uuid::Uuid::new_v4().to_string()),
        name: Some(customer_id.clone()),
    };
    let shipment = match post_json(http, &st.cfg.shipping_url, &shipment_req.to_json(true)).await {
        Ok(Value::Null) => None,
        Ok(v) => Some(Shipment::from_json(&v)),
        Err(e) => return e.into_response(PATH),
    };

    let mut order = CustomerOrder {
        id: Some(ObjectId::new().to_hex()),
        customer_id: Some(customer_id),
        customer: Some(customer),
        address: Some(address),
        card: Some(card),
        items: Some(items),
        shipment,
        date: Some(Utc::now()),
        total: amount,
    };
    // Mongo stores millisecond precision; keep the response consistent.
    order.date = order
        .date
        .and_then(|d| chrono::DateTime::from_timestamp_millis(d.timestamp_millis()));
    if let Err(e) = st.orders.insert_one(order.to_bson()).await {
        return db_error(e, PATH);
    }
    hal(StatusCode::CREATED, &order.to_json())
}

// --------------------------------------------------------------- health

async fn health(State(st): State<AppState>) -> Response {
    let now = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let db_ok = matches!(
        tokio::time::timeout(
            st.cfg.db_timeout + Duration::from_millis(500),
            st.db.run_command(doc! {"buildInfo": 1}),
        )
        .await,
        Ok(Ok(_))
    );
    let v = json!({"health": [
        {"service": "orders", "status": "OK", "date": now},
        {"service": "orders-db", "status": if db_ok {"OK"} else {"err"}, "date": now},
    ]});
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, APP_JSON)],
        v.to_string(),
    )
        .into_response()
}

// ------------------------------------------------------------ fallbacks

async fn not_found(OriginalUri(uri): OriginalUri) -> Response {
    spring_error(
        StatusCode::NOT_FOUND,
        None,
        "No message available",
        uri.path(),
    )
}

async fn method_not_allowed(method: Method, OriginalUri(uri): OriginalUri) -> Response {
    spring_error(
        StatusCode::METHOD_NOT_ALLOWED,
        Some("org.springframework.web.HttpRequestMethodNotSupportedException"),
        &format!("Request method '{method}' not supported"),
        uri.path(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_id_like_java_regex() {
        assert_eq!(
            parse_id("http://user/customers/57a98d98e4b00679b4a830b2").as_deref(),
            Some("57a98d98e4b00679b4a830b2")
        );
        assert_eq!(
            parse_id("http://x/c/abc-def_1").as_deref(),
            Some("abc-def_1")
        );
        assert_eq!(parse_id("http://x/c/"), None);
    }

    #[test]
    fn total_uses_java_float_arithmetic() {
        let items = vec![
            Item {
                id: None,
                item_id: Some("a".into()),
                quantity: 1,
                unit_price: 18.0,
            },
            Item {
                id: None,
                item_id: Some("b".into()),
                quantity: 2,
                unit_price: 15.0,
            },
        ];
        assert_eq!(calculate_total(&items), 48f32 + 4.99f32);
        // Rendered exactly like Java (`Float.toString`).
        assert_eq!(f32_value(calculate_total(&items)).to_string(), "52.989998");
        assert_eq!(calculate_total(&[]), 4.99f32);
    }

    #[test]
    fn sort_parsing() {
        assert_eq!(
            parse_sort(&["date,desc", "customerId"]),
            vec![
                SortOrder {
                    property: "date".into(),
                    ascending: false
                },
                SortOrder {
                    property: "customerId".into(),
                    ascending: true
                },
            ]
        );
        assert_eq!(sort_doc(&parse_sort(&["id"])).unwrap(), doc! {"_id": 1});
        assert!(parse_sort(&[""]).is_empty());
    }

    #[test]
    fn base_url_from_headers() {
        let mut h = HeaderMap::new();
        h.insert("host", "orders".parse().unwrap());
        assert_eq!(base_url(&h), "http://orders");
        h.insert("x-forwarded-host", "shop.example:8080".parse().unwrap());
        h.insert("x-forwarded-proto", "https".parse().unwrap());
        assert_eq!(base_url(&h), "https://shop.example:8080");
    }
}
