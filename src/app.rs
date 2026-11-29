//! HTTP surface of the service, mirroring the Spring Boot / Spring Data REST endpoints.

use crate::config::Config;
use crate::hal::{base_uri, link, page_links, parse_sort, query_pairs, templated, PageRequest};
use crate::jackson::{float_value, to_pretty_string};
use crate::metrics::Metrics;
use crate::model::{calculate_total, format_health_date, CustomerOrder, Shipment, View};
use crate::services::{parse_id, CallError, Downstream, PaymentRequest};
use crate::store::OrderStore;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use axum::Router;
use bson::oid::ObjectId;
use chrono::Utc;
use serde_json::{json, Map, Value};
use std::sync::Arc;
use std::time::Instant;

pub const HAL_JSON: &str = "application/hal+json;charset=UTF-8";
pub const JSON: &str = "application/json;charset=UTF-8";
const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";
const MAX_BODY: usize = 1024 * 1024;

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    service: String,
    application_context: HeaderValue,
    store: Arc<dyn OrderStore>,
    downstream: Downstream,
    metrics: Metrics,
}

impl AppState {
    pub fn new(config: &Config, store: Arc<dyn OrderStore>, downstream: Downstream) -> Self {
        let context = format!("{}:{}", config.application_name, config.port);
        AppState {
            inner: Arc::new(Inner {
                service: config.application_name.clone(),
                application_context: HeaderValue::from_str(&context)
                    .unwrap_or_else(|_| HeaderValue::from_static("orders")),
                store,
                downstream,
                metrics: Metrics::new(),
            }),
        }
    }
}

pub fn router(state: AppState) -> Router {
    Router::new().fallback(dispatch).with_state(state)
}

/// Every request goes through a single dispatcher so that routing, trailing-slash handling,
/// 404 bodies and metric route labels can follow Spring MVC exactly.
async fn dispatch(State(state): State<AppState>, request: Request) -> Response {
    let started = Instant::now();
    let (parts, body) = request.into_parts();
    let method = if parts.method == Method::HEAD {
        Method::GET
    } else {
        parts.method.clone()
    };
    let raw_path = parts.uri.path().to_string();
    let path = if raw_path.len() > 1 {
        raw_path.trim_end_matches('/')
    } else {
        raw_path.as_str()
    };
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let ctx = Ctx {
        state: &state,
        headers: &parts.headers,
        query: parts.uri.query(),
        path: &raw_path,
    };

    let (route, mut response) = match (&parts.method, segments.as_slice()) {
        (&Method::OPTIONS, _) if allowed_methods(&segments).is_some() => (
            None,
            options(allowed_methods(&segments).unwrap_or_default()),
        ),
        (&Method::OPTIONS, ["profile", "orders"]) => (None, ctx.not_acceptable()),
        (&Method::HEAD, [] | ["orders", "search"] | ["orders", "search", "customerId"]) => {
            (None, empty(StatusCode::NO_CONTENT))
        }
        (&Method::HEAD, ["orders"]) => (Some("/orders"), ctx.head_collection()),
        (&Method::HEAD, ["orders", id]) => (Some("/{repository}/{id}"), ctx.head_order(id).await),
        _ => match (&method, segments.as_slice()) {
            (&Method::GET, []) => (Some("/"), ctx.root()),
            (&Method::GET, ["health"]) => (Some("/health"), ctx.health().await),
            (&Method::GET, ["metrics"]) => (None, ctx.metrics()),
            (&Method::POST, ["orders"]) => {
                let body = axum::body::to_bytes(body, MAX_BODY)
                    .await
                    .unwrap_or_default();
                (Some("/orders"), ctx.new_order(body).await)
            }
            (&Method::GET, ["orders"]) => (Some("/orders"), ctx.list().await),
            (&Method::GET, ["orders", "search"]) => {
                (Some("/{repository}/{id}"), ctx.search_links())
            }
            (&Method::GET, ["orders", "search", "customerId"]) => (
                Some("/{repository}/{id}/{property}"),
                ctx.find_by_customer_id().await,
            ),
            (&Method::GET, ["orders", "search", _]) => (
                Some("/{repository}/{id}/{property}"),
                empty(StatusCode::NOT_FOUND),
            ),
            (&Method::GET, ["orders", id]) => (Some("/{repository}/{id}"), ctx.get_order(id).await),
            (&Method::DELETE, ["orders", id]) => {
                (Some("/{repository}/{id}"), ctx.delete_order(id).await)
            }
            // The Java entity cannot be deserialised by Spring Data REST (conflicting `setItems`
            // overloads), so PUT on an item resource always failed with 400; keep that contract.
            (&Method::PUT, ["orders", _]) => (Some("/{repository}/{id}"), ctx.put_unsupported()),
            (&Method::GET, ["orders", _, _]) => (
                Some("/{repository}/{id}/{property}"),
                empty(StatusCode::NOT_FOUND),
            ),
            (&Method::GET, ["profile"]) => (Some("/profile"), ctx.profile()),
            (&Method::GET, ["profile", "orders"]) => (Some("/profile/{repository}"), ctx.alps()),
            _ => (
                None,
                ctx.error(StatusCode::NOT_FOUND, None, "No message available"),
            ),
        },
    };

    response.headers_mut().insert(
        "x-application-context",
        state.inner.application_context.clone(),
    );
    if let Some(route) = route {
        state.inner.metrics.observe(
            &state.inner.service,
            method.as_str(),
            route,
            response.status().as_u16(),
            started.elapsed().as_secs_f64(),
        );
    }
    response
}

/// Spring's `OPTIONS` answers: the `Allow` header of each mapped resource.
fn allowed_methods(segments: &[&str]) -> Option<&'static str> {
    Some(match segments {
        [] | ["health"] => "GET,HEAD",
        ["orders"] => "GET,POST,HEAD,OPTIONS",
        ["orders", "search"] | ["orders", "search", "customerId"] | ["profile"] => "GET",
        ["orders", _] => "DELETE,GET,HEAD,PUT,OPTIONS,PATCH",
        ["metrics"] => "GET, HEAD, POST, TRACE, OPTIONS",
        _ => return None,
    })
}

fn options(allow: &'static str) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::ALLOW, allow);
    if allow.contains("PATCH") {
        for patch in [
            "application/merge-patch+json",
            "application/json-patch+json",
            "application/json",
        ] {
            builder = builder.header("accept-patch", patch);
        }
    }
    builder.body(Body::empty()).expect("valid response")
}

/// Spring Data REST answers `HEAD` on repository resources with `204` and the resource links.
fn head_links(links: &[(String, &str)]) -> Response {
    let value = links
        .iter()
        .map(|(href, rel)| format!("<{href}>;rel=\"{rel}\""))
        .collect::<Vec<_>>()
        .join(",");
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::LINK, value)
        .body(Body::empty())
        .expect("valid response")
}

fn respond(status: StatusCode, content_type: &'static str, body: String) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .expect("valid response")
}

fn hal(status: StatusCode, value: &Value) -> Response {
    respond(status, HAL_JSON, to_pretty_string(value))
}

fn empty(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .body(Body::empty())
        .expect("valid response")
}

struct Ctx<'a> {
    state: &'a AppState,
    headers: &'a HeaderMap,
    query: Option<&'a str>,
    path: &'a str,
}

impl Ctx<'_> {
    fn base(&self) -> String {
        base_uri(self.headers)
    }

    fn store(&self) -> &dyn OrderStore {
        self.state.inner.store.as_ref()
    }

    /// Spring Boot's `BasicErrorController` body.
    fn error(&self, status: StatusCode, exception: Option<&str>, message: &str) -> Response {
        let mut body = Map::new();
        body.insert("timestamp".into(), json!(Utc::now().timestamp_millis()));
        body.insert("status".into(), json!(status.as_u16()));
        body.insert(
            "error".into(),
            json!(status.canonical_reason().unwrap_or_default()),
        );
        if let Some(exception) = exception {
            body.insert("exception".into(), json!(exception));
        }
        body.insert("message".into(), json!(message));
        body.insert("path".into(), json!(self.path));
        respond(status, JSON, Value::Object(body).to_string())
    }

    fn storage_error(&self, err: crate::mongo::MongoError) -> Response {
        tracing::error!(error = %err, "MongoDB request failed");
        self.error(
            StatusCode::INTERNAL_SERVER_ERROR,
            Some("org.springframework.dao.DataAccessResourceFailureException"),
            &err.to_string(),
        )
    }

    fn order_resource(&self, base: &str, order: &CustomerOrder) -> Value {
        let mut body = order.to_json(View::Resource);
        let href = format!("{base}/orders/{}", order.id.as_deref().unwrap_or_default());
        body.insert(
            "_links".into(),
            json!({ "self": link(&href), "order": link(&href) }),
        );
        Value::Object(body)
    }

    fn root(&self) -> Response {
        let base = self.base();
        hal(
            StatusCode::OK,
            &json!({ "_links": {
                "customerOrders": templated(format!("{base}/orders{{?page,size,sort}}")),
                "profile": link(format!("{base}/profile")),
            }}),
        )
    }

    async fn health(&self) -> Response {
        let now = Utc::now();
        let app = json!({ "service": self.state.inner.service, "status": "OK", "date": format_health_date(&now) });
        let db_status = match self.store().ping().await {
            Ok(()) => "OK",
            Err(e) => {
                tracing::warn!(error = %e, "health check: MongoDB unavailable");
                "err"
            }
        };
        let db = json!({ "service": "orders-db", "status": db_status, "date": format_health_date(&Utc::now()) });
        respond(
            StatusCode::OK,
            JSON,
            json!({ "health": [app, db] }).to_string(),
        )
    }

    fn metrics(&self) -> Response {
        respond(
            StatusCode::OK,
            METRICS_CONTENT_TYPE,
            self.state.inner.metrics.render(),
        )
    }

    async fn list(&self) -> Response {
        let base = self.base();
        let request = PageRequest::from_query(&query_pairs(self.query));
        let total = match self.store().count().await {
            Ok(t) => t,
            Err(e) => return self.storage_error(e),
        };
        let skip = request.page.saturating_mul(request.size);
        let orders = if skip < total {
            match self
                .store()
                .find_page(&request.sort, skip, request.size)
                .await
            {
                Ok(o) => o,
                Err(e) => return self.storage_error(e),
            }
        } else {
            Vec::new()
        };
        let embedded: Vec<Value> = orders
            .iter()
            .map(|o| self.order_resource(&base, o))
            .collect();
        let (links, page) = page_links(&base, &request, total);
        hal(
            StatusCode::OK,
            &json!({ "_embedded": { "customerOrders": embedded }, "_links": links, "page": page }),
        )
    }

    async fn get_order(&self, id: &str) -> Response {
        match self.store().find_by_id(id).await {
            Ok(Some(order)) => hal(StatusCode::OK, &self.order_resource(&self.base(), &order)),
            Ok(None) => empty(StatusCode::NOT_FOUND),
            Err(e) => self.storage_error(e),
        }
    }

    fn head_collection(&self) -> Response {
        let base = self.base();
        let query = self.query.map(|q| format!("?{q}")).unwrap_or_default();
        head_links(&[
            (format!("{base}/orders{query}"), "self"),
            (format!("{base}/profile/orders"), "profile"),
            (format!("{base}/orders/search"), "search"),
        ])
    }

    async fn head_order(&self, id: &str) -> Response {
        match self.store().find_by_id(id).await {
            Ok(Some(_)) => {
                let href = format!("{}/orders/{id}", self.base());
                head_links(&[(href.clone(), "self"), (href, "order")])
            }
            Ok(None) => empty(StatusCode::NOT_FOUND),
            Err(e) => self.storage_error(e),
        }
    }

    fn not_acceptable(&self) -> Response {
        let mut response = self.error(
            StatusCode::NOT_ACCEPTABLE,
            Some("org.springframework.web.HttpMediaTypeNotAcceptableException"),
            "Could not find acceptable representation",
        );
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(HAL_JSON));
        response
    }

    async fn delete_order(&self, id: &str) -> Response {
        match self.store().delete(id).await {
            Ok(true) => empty(StatusCode::NO_CONTENT),
            Ok(false) => empty(StatusCode::NOT_FOUND),
            Err(e) => self.storage_error(e),
        }
    }

    fn search_links(&self) -> Response {
        let base = self.base();
        hal(
            StatusCode::OK,
            &json!({ "_links": {
                "findByCustomerId": templated(format!("{base}/orders/search/customerId{{?custId}}")),
                "self": link(format!("{base}/orders/search")),
            }}),
        )
    }

    async fn find_by_customer_id(&self) -> Response {
        let base = self.base();
        let pairs = query_pairs(self.query);
        let customer_id = pairs
            .iter()
            .find(|(k, _)| k == "custId")
            .map(|(_, v)| v.as_str());
        let orders = match self
            .store()
            .find_by_customer_id(customer_id, &parse_sort(&pairs))
            .await
        {
            Ok(o) => o,
            Err(e) => return self.storage_error(e),
        };
        let embedded: Vec<Value> = orders
            .iter()
            .map(|o| self.order_resource(&base, o))
            .collect();
        let mut self_href = format!("{base}/orders/search/customerId");
        if let Some(q) = self.query.filter(|q| !q.is_empty()) {
            self_href.push('?');
            self_href.push_str(q);
        }
        hal(
            StatusCode::OK,
            &json!({ "_embedded": { "customerOrders": embedded }, "_links": { "self": link(self_href) } }),
        )
    }

    fn profile(&self) -> Response {
        let base = self.base();
        hal(
            StatusCode::OK,
            &json!({ "_links": {
                "self": link(format!("{base}/profile")),
                "customerOrders": link(format!("{base}/profile/orders")),
            }}),
        )
    }

    fn alps(&self) -> Response {
        let body = include_str!("alps_orders.json").replace("{base}", &self.base());
        respond(StatusCode::OK, "application/alps+json", body)
    }

    async fn new_order(&self, body: Bytes) -> Response {
        let content_type = self
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream");
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if !(mime == "application/json"
            || (mime.starts_with("application/") && mime.ends_with("+json")))
        {
            let message = format!(
                "No suitable HttpMessageConverter found to read request body into object of type class \
                 works.weave.socks.orders.entities.CustomerOrder from request with content type of {content_type}!"
            );
            return respond(
                StatusCode::BAD_REQUEST,
                JSON,
                json!({ "cause": null, "message": message }).to_string(),
            );
        }
        let resource: Map<String, Value> = match serde_json::from_slice(&body) {
            Ok(Value::Object(m)) => m,
            Ok(_) => return self.unreadable("Can not deserialize instance of NewOrderResource"),
            Err(e) => return self.unreadable(&e.to_string()),
        };
        let field = |name: &str| match resource.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(other) => Err(format!("Can not deserialize java.net.URI from {other}")),
        };
        let (address, customer, card, items) = match (
            field("address"),
            field("customer"),
            field("card"),
            field("items"),
        ) {
            (Ok(a), Ok(cu), Ok(ca), Ok(i)) => (a, cu, ca, i),
            (Err(e), ..) | (_, Err(e), ..) | (_, _, Err(e), _) | (.., Err(e)) => {
                return self.unreadable(&e)
            }
        };
        let (Some(address), Some(customer), Some(card), Some(items)) =
            (address, customer, card, items)
        else {
            return self.error(
                StatusCode::NOT_ACCEPTABLE,
                Some("works.weave.socks.orders.controllers.OrdersController$InvalidOrderException"),
                "Invalid order request. Order requires customer, address, card and items.",
            );
        };
        match self.place_order(&address, &customer, &card, &items).await {
            Ok(order) => respond(
                StatusCode::CREATED,
                HAL_JSON,
                to_pretty_string(&Value::Object(order.to_json(View::Entity))),
            ),
            Err(OrderError::Declined(message)) => self.error(
                StatusCode::NOT_ACCEPTABLE,
                Some("works.weave.socks.orders.controllers.OrdersController$PaymentDeclinedException"),
                &message,
            ),
            Err(OrderError::Call(CallError::Timeout)) => self.error(
                StatusCode::INTERNAL_SERVER_ERROR,
                Some("java.lang.IllegalStateException"),
                "Unable to create order due to timeout from one of the services.",
            ),
            Err(OrderError::Call(CallError::Io(e))) => {
                tracing::warn!(error = %e, "downstream call failed");
                self.error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Some("java.lang.IllegalStateException"),
                    "Unable to create order due to unspecified IO error.",
                )
            }
            Err(OrderError::Internal(message)) => self.error(
                StatusCode::INTERNAL_SERVER_ERROR,
                Some("java.lang.IllegalStateException"),
                &message,
            ),
            Err(OrderError::Store(e)) => self.storage_error(e),
        }
    }

    fn put_unsupported(&self) -> Response {
        let message =
            "Could not read document: Conflicting setter definitions for property \"items\": \
                       works.weave.socks.orders.entities.CustomerOrder#setItems(1 params) vs \
                       works.weave.socks.orders.entities.CustomerOrder#setItems(1 params)";
        respond(
            StatusCode::BAD_REQUEST,
            HAL_JSON,
            json!({ "cause": null, "message": message }).to_string(),
        )
    }

    fn unreadable(&self, detail: &str) -> Response {
        self.error(
            StatusCode::BAD_REQUEST,
            Some("org.springframework.http.converter.HttpMessageNotReadableException"),
            &format!("Could not read document: {detail}"),
        )
    }

    /// The `OrdersController.newOrder` flow: fetch the order's parts concurrently, take
    /// payment, request shipping, then persist.
    async fn place_order(
        &self,
        address_uri: &str,
        customer_uri: &str,
        card_uri: &str,
        items_uri: &str,
    ) -> Result<CustomerOrder, OrderError> {
        let ds = &self.state.inner.downstream;
        let (address, customer, card, items) = tokio::join!(
            ds.address(address_uri),
            ds.customer(customer_uri),
            ds.card(card_uri),
            ds.items(items_uri),
        );
        let (address, customer, card, items) = (address?, customer?, card?, items?);

        let amount = calculate_total(&items);
        let payment = PaymentRequest {
            address: address.content.to_json(View::Entity),
            card: card.content.to_json(View::Entity),
            customer: customer.content.to_json(View::Entity),
            amount: float_value(amount),
        };
        let response = ds
            .authorise(&payment)
            .await?
            .ok_or_else(|| OrderError::Declined("Unable to parse authorisation packet".into()))?;
        if !response.authorised {
            return Err(OrderError::Declined(response.message.unwrap_or_default()));
        }

        let self_href = customer.self_href.clone().unwrap_or_default();
        let customer_id = parse_id(&self_href).ok_or_else(|| {
            OrderError::Internal(format!("Could not parse user ID from: {self_href}"))
        })?;
        let shipment = ds
            .ship(&Shipment {
                id: Some(uuid::Uuid::new_v4().to_string()),
                name: Some(customer_id.clone()),
            })
            .await?;

        let order = CustomerOrder {
            id: Some(ObjectId::new().to_hex()),
            customer_id: Some(customer_id),
            customer: Some(customer.content),
            address: Some(address.content),
            card: Some(card.content),
            items: Some(items),
            shipment,
            date: Some(Utc::now()),
            total: amount,
        };
        self.store()
            .insert(&order)
            .await
            .map_err(OrderError::Store)?;
        Ok(order)
    }
}

enum OrderError {
    Declined(String),
    Call(CallError),
    Internal(String),
    Store(crate::mongo::MongoError),
}

impl From<CallError> for OrderError {
    fn from(e: CallError) -> Self {
        OrderError::Call(e)
    }
}
