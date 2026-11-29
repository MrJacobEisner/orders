use std::{
    env,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{MatchedPath, OriginalUri, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{SecondsFormat, Utc};
use futures_util::TryStreamExt;
use mongodb::{
    Client, Collection, Database, IndexModel,
    bson::{self, Bson, DateTime, Document, doc, oid::ObjectId},
    options::ClientOptions,
};
use prometheus::{Encoder, HistogramVec, TextEncoder, histogram_opts};
use reqwest::Url;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

const HAL: &str = "application/hal+json";
const SHIPPING_COST: f32 = 4.99;

#[derive(Clone)]
struct App {
    db: Database,
    http: reqwest::Client,
    users: Url,
    carts: Url,
    payment: Url,
    shipping: Url,
    latency: HistogramVec,
}

impl App {
    fn orders(&self) -> Collection<Document> {
        self.db.collection("customerOrder")
    }
}

#[derive(Debug)]
struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.0;
        (
            status,
            Json(json!({
                "status": status.as_u16(),
                "error": status.canonical_reason(),
                "message": self.1,
            })),
        )
            .into_response()
    }
}

fn bad_request(message: &str) -> ApiError {
    ApiError(StatusCode::NOT_ACCEPTABLE, message.into())
}

fn database_error(error: impl std::fmt::Display) -> ApiError {
    eprintln!("Orders database operation failed: {error}");
    ApiError(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Orders database operation failed".into(),
    )
}

fn upstream_error(error: reqwest::Error) -> ApiError {
    let status = if error.is_timeout() {
        StatusCode::GATEWAY_TIMEOUT
    } else {
        StatusCode::BAD_GATEWAY
    };
    ApiError(
        status,
        "Unable to create order due to an upstream service error".into(),
    )
}

fn hal(status: StatusCode, value: Value) -> Response {
    (status, [(header::CONTENT_TYPE, HAL)], Json(value)).into_response()
}

fn timestamp(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn origin(headers: &HeaderMap) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .unwrap_or("orders");
    format!("http://{host}")
}

// Spring Data writes BSON ObjectIds for @Id fields and BSON datetimes for order dates.
fn from_bson(value: Bson) -> Value {
    match value {
        Bson::ObjectId(id) => json!(id.to_hex()),
        Bson::DateTime(date) => json!(timestamp(date.timestamp_millis())),
        Bson::Document(document) => Value::Object(
            document
                .into_iter()
                .filter(|(key, _)| key != "_class")
                .map(|(key, value)| {
                    let key = if key == "_id" { "id".to_owned() } else { key };
                    (key, from_bson(value))
                })
                .collect(),
        ),
        Bson::Array(array) => Value::Array(array.into_iter().map(from_bson).collect()),
        other => other.into_relaxed_extjson(),
    }
}

fn to_bson(value: Value) -> Result<Bson, bson::ser::Error> {
    match value {
        Value::Object(object) => {
            let mut document = Document::new();
            for (key, value) in object {
                if key == "id" {
                    if let Some(id) = value.as_str() {
                        let id = ObjectId::parse_str(id)
                            .map(Bson::ObjectId)
                            .unwrap_or_else(|_| Bson::String(id.into()));
                        document.insert("_id", id);
                    }
                } else {
                    document.insert(key, to_bson(value)?);
                }
            }
            Ok(Bson::Document(document))
        }
        Value::Array(array) => array
            .into_iter()
            .map(to_bson)
            .collect::<Result<Vec<_>, _>>()
            .map(Bson::Array),
        other => bson::to_bson(&other),
    }
}

fn order_resource(document: Document, base: &str) -> Value {
    let mut order = from_bson(Bson::Document(document));
    if let Some(id) = order["id"].as_str() {
        let href = format!("{base}/orders/{id}");
        order["_links"] = json!({"self": {"href": href}, "order": {"href": href}});
    }
    order
}

#[derive(Deserialize)]
struct NewOrder {
    customer: Option<Url>,
    address: Option<Url>,
    card: Option<Url>,
    items: Option<Url>,
}

#[derive(Deserialize)]
struct PaymentResponse {
    authorised: bool,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: Option<String>,
    item_id: String,
    quantity: i32,
    unit_price: f32,
}

fn resource_path<'a>(url: &'a Url, origin: &Url, prefix: &str) -> Result<Vec<&'a str>, ApiError> {
    let segments: Vec<_> = url.path_segments().into_iter().flatten().collect();
    if url.origin() != origin.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || segments.first() != Some(&prefix)
        || segments[1..].iter().any(|segment| {
            segment.is_empty()
                || !segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        return Err(bad_request(
            "Order reference is outside the configured service endpoint",
        ));
    }
    Ok(segments)
}

async fn request_json<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> Result<T, ApiError> {
    let response = request.send().await.map_err(upstream_error)?;
    if !response.status().is_success() {
        return Err(ApiError(
            StatusCode::BAD_GATEWAY,
            "Order dependency rejected the request".into(),
        ));
    }
    response.json().await.map_err(upstream_error)
}

fn selected(value: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .map(|field| (field.to_string(), value[*field].clone()))
            .collect(),
    )
}

async fn create_order(
    State(app): State<App>,
    Json(input): Json<NewOrder>,
) -> Result<Response, ApiError> {
    let NewOrder {
        customer: Some(customer_url),
        address: Some(address_url),
        card: Some(card_url),
        items: Some(items_url),
    } = input
    else {
        return Err(bad_request(
            "Order requires customer, address, card and items",
        ));
    };

    let customer_path = resource_path(&customer_url, &app.users, "customers")?;
    let address_path = resource_path(&address_url, &app.users, "addresses")?;
    let card_path = resource_path(&card_url, &app.users, "cards")?;
    let items_path = resource_path(&items_url, &app.carts, "carts")?;
    let ([_, customer_id], [_, _], [_, _], [_, cart_id, "items"]) = (
        customer_path.as_slice(),
        address_path.as_slice(),
        card_path.as_slice(),
        items_path.as_slice(),
    ) else {
        return Err(bad_request("Invalid order reference path"));
    };
    if customer_id != cart_id {
        return Err(bad_request("Cart does not belong to the order customer"));
    }

    let (customer, address, card, items): (Value, Value, Value, Vec<Item>) = tokio::try_join!(
        request_json(app.http.get(customer_url.as_str())),
        request_json(app.http.get(address_url)),
        request_json(app.http.get(card_url)),
        request_json(app.http.get(items_url)),
    )?;
    let subtotal = items
        .iter()
        .map(|item| f64::from(item.quantity as f32 * item.unit_price))
        .sum::<f64>();
    let total = subtotal as f32 + SHIPPING_COST;
    let mut customer = selected(&customer, &["id", "firstName", "lastName", "username"]);
    customer["addresses"] = json!([]);
    customer["cards"] = json!([]);
    let address = selected(
        &address,
        &["id", "number", "street", "city", "postcode", "country"],
    );
    let card = selected(&card, &["id", "longNum", "expires", "ccv"]);

    let payment: PaymentResponse = request_json(app.http.post(app.payment.as_str()).json(&json!({
        "customer": customer, "address": address, "card": card, "amount": total,
    })))
    .await?;
    if !payment.authorised {
        return Err(bad_request(&payment.message));
    }

    let shipment_id = Uuid::new_v4().to_string();
    let shipment: Value = request_json(app.http.post(app.shipping.as_str()).json(&json!({
        "id": shipment_id, "name": customer_id,
    })))
    .await?;
    let items: Vec<Value> = items
        .into_iter()
        .map(|item| {
            json!({
                "id": item.id,
                "itemId": item.item_id,
                "quantity": item.quantity,
                "unitPrice": item.unit_price,
            })
        })
        .collect();
    let id = ObjectId::new();
    let date = DateTime::now();
    let mut order = json!({
        "id": id.to_hex(), "customerId": customer_id, "customer": customer, "address": address,
        "card": card, "items": items, "shipment": shipment, "total": total,
    });
    let Bson::Document(mut document) = to_bson(order.clone()).map_err(database_error)? else {
        unreachable!("order is a JSON object");
    };
    document.insert("date", date);
    document.insert("_class", "works.weave.socks.orders.entities.CustomerOrder");
    app.orders()
        .insert_one(document)
        .await
        .map_err(database_error)?;
    order["date"] = json!(timestamp(date.timestamp_millis()));
    Ok(hal(StatusCode::CREATED, order))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct OrdersQuery {
    cust_id: Option<String>,
    sort: Option<String>,
    page: Option<u64>,
    size: Option<u32>,
}

fn sort_order(query: &OrdersQuery) -> Document {
    match query.sort.as_deref() {
        Some("date,desc") => doc! {"date": -1, "_id": -1},
        Some("date" | "date,asc") => doc! {"date": 1, "_id": 1},
        _ => doc! {"_id": 1},
    }
}

async fn list_orders(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<OrdersQuery>,
) -> Result<Response, ApiError> {
    let base = origin(&headers);
    let page = query.page.unwrap_or(0);
    let size = query.size.unwrap_or(20).clamp(1, 1000);
    let count = app
        .orders()
        .count_documents(doc! {})
        .await
        .map_err(database_error)?;
    let orders = app
        .orders()
        .find(doc! {})
        .sort(sort_order(&query))
        .skip(page.saturating_mul(u64::from(size)))
        .limit(i64::from(size))
        .await
        .map_err(database_error)?
        .try_collect::<Vec<_>>()
        .await
        .map_err(database_error)?;
    let resources: Vec<_> = orders
        .into_iter()
        .map(|order| order_resource(order, &base))
        .collect();
    Ok(hal(
        StatusCode::OK,
        json!({
            "_embedded": {"customerOrders": resources},
            "_links": {
                "self": {"href": format!("{base}{uri}")},
                "profile": {"href": format!("{base}/profile/orders")},
                "search": {"href": format!("{base}/orders/search")},
            },
            "page": {"size": size, "totalElements": count, "totalPages": count.div_ceil(u64::from(size)), "number": page},
        }),
    ))
}

async fn find_orders(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<OrdersQuery>,
) -> Result<Response, ApiError> {
    let customer = query
        .cust_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "custId is required".into()))?;
    let base = origin(&headers);
    let orders = app
        .orders()
        .find(doc! {"customerId": customer})
        .sort(sort_order(&query))
        .await
        .map_err(database_error)?
        .try_collect::<Vec<_>>()
        .await
        .map_err(database_error)?;
    let resources: Vec<_> = orders
        .into_iter()
        .map(|order| order_resource(order, &base))
        .collect();
    Ok(hal(
        StatusCode::OK,
        json!({
            "_embedded": {"customerOrders": resources},
            "_links": {"self": {"href": format!("{base}{uri}")}},
        }),
    ))
}

async fn retrieve_order(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let mut identifiers = vec![Bson::String(id.clone())];
    if let Ok(object_id) = ObjectId::parse_str(&id) {
        identifiers.push(Bson::ObjectId(object_id));
    }
    let order = app
        .orders()
        .find_one(doc! {"_id": {"$in": identifiers}})
        .await
        .map_err(database_error)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Order not found".into()))?;
    Ok(hal(
        StatusCode::OK,
        order_resource(order, &origin(&headers)),
    ))
}

async fn search(headers: HeaderMap) -> Response {
    let base = origin(&headers);
    hal(
        StatusCode::OK,
        json!({
            "_links": {
                "findByCustomerId": {"href": format!("{base}/orders/search/customerId{{?custId}}"), "templated": true},
                "self": {"href": format!("{base}/orders/search")},
            },
        }),
    )
}

async fn health(State(app): State<App>) -> Json<Value> {
    let database_status = if app.db.run_command(doc! {"ping": 1}).await.is_ok() {
        "OK"
    } else {
        "err"
    };
    let date = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    Json(json!({"health": [
        {"service": "orders", "status": "OK", "date": date},
        {"service": "orders-db", "status": database_status, "date": date},
    ]}))
}

async fn observe(State(app): State<App>, request: Request, next: Next) -> Response {
    let started = Instant::now();
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let method = request.method().clone();
    let response = next.run(request).await;
    if let Some(path) = path {
        app.latency
            .with_label_values(&["orders", method.as_str(), &path, response.status().as_str()])
            .observe(started.elapsed().as_secs_f64());
    }
    response
}

async fn metrics() -> impl IntoResponse {
    let encoder = TextEncoder::new();
    (
        [(header::CONTENT_TYPE, encoder.format_type().to_owned())],
        encoder
            .encode_to_string(&prometheus::gather())
            .unwrap_or_default(),
    )
}

fn service_url(
    key: &str,
    service: &str,
    domain: &str,
    path: &str,
) -> Result<Url, Box<dyn std::error::Error>> {
    Ok(Url::parse(&env::var(key).unwrap_or_else(|_| {
        format!("http://{service}{domain}{path}")
    }))?)
}

fn router(app: App) -> Router {
    Router::new()
        .route("/orders", get(list_orders).post(create_order))
        .route("/orders/{id}", get(retrieve_order))
        .route("/orders/search", get(search))
        .route("/orders/search/customerId", get(find_orders))
        .route("/health", get(health))
        .route("/metrics", get(metrics))
        .layer(middleware::from_fn_with_state(app.clone(), observe))
        .with_state(app)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let timeout = Duration::from_secs(
        env::var("HTTP_TIMEOUT")
            .unwrap_or_else(|_| "5".into())
            .parse()?,
    );
    let domain = env::var("DOMAIN")
        .or_else(|_| env::var("domain"))
        .ok()
        .filter(|domain| !domain.is_empty())
        .map(|domain| format!(".{domain}"))
        .unwrap_or_default();
    let mongo_uri = env::var("MONGO_URI").unwrap_or_else(|_| {
        format!(
            "mongodb://{}:27017/data",
            env::var("db").unwrap_or_else(|_| "orders-db".into())
        )
    });
    let mut options = ClientOptions::parse(&mongo_uri).await?;
    options
        .server_selection_timeout
        .get_or_insert(Duration::from_secs(5));
    let client = Client::with_options(options)?;
    let db = client
        .default_database()
        .unwrap_or_else(|| client.database("data"));
    let latency = HistogramVec::new(
        histogram_opts!(
            "http_request_duration_seconds",
            "Request duration in seconds."
        ),
        &["service", "method", "path", "status_code"],
    )?;
    prometheus::register(Box::new(latency.clone()))?;
    let app = App {
        db,
        http: reqwest::Client::builder()
            .timeout(timeout)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        users: service_url("USERS_ORIGIN", "user", &domain, "")?,
        carts: service_url("CARTS_ORIGIN", "carts", &domain, "")?,
        payment: service_url("PAYMENT_URL", "payment", &domain, "/paymentAuth")?,
        shipping: service_url("SHIPPING_URL", "shipping", &domain, "/shipping")?,
        latency,
    };
    let orders = app.orders();
    tokio::spawn(async move {
        let index = IndexModel::builder()
            .keys(doc! {"customerId": 1, "date": 1, "_id": 1})
            .build();
        if let Err(error) = orders.create_index(index).await {
            eprintln!("Could not create orders lookup index: {error}");
        }
    });
    let port: u16 = env::var("PORT")
        .or_else(|_| env::var("port"))
        .unwrap_or_else(|_| "8082".into())
        .parse()?;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    eprintln!("Orders listening on port {port}");
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let mut terminate =
                    signal(SignalKind::terminate()).expect("install SIGTERM handler");
                tokio::select! {
                    _ = terminate.recv() => {},
                    _ = tokio::signal::ctrl_c() => {},
                }
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    fn test_app() -> App {
        App {
            db: Client::with_options(ClientOptions::default())
                .unwrap()
                .database("data"),
            http: reqwest::Client::new(),
            users: Url::parse("http://user").unwrap(),
            carts: Url::parse("http://carts").unwrap(),
            payment: Url::parse("http://payment/paymentAuth").unwrap(),
            shipping: Url::parse("http://shipping/shipping").unwrap(),
            latency: HistogramVec::new(
                histogram_opts!("orders_test_duration", "Test request duration."),
                &["service", "method", "path", "status_code"],
            )
            .unwrap(),
        }
    }

    #[test]
    fn reads_spring_data_order_as_hal() {
        let id = ObjectId::new();
        let card_id = ObjectId::new();
        let order = order_resource(
            doc! {
                "_id": id,
                "date": DateTime::from_millis(0),
                "card": {"_id": card_id, "expires": "12/29"},
                "items": [{"itemId": "sku", "quantity": 2, "unitPrice": 3.0}],
                "_class": "works.weave.socks.orders.entities.CustomerOrder",
            },
            "http://orders",
        );
        assert_eq!(order["id"], id.to_hex());
        assert_eq!(order["date"], "1970-01-01T00:00:00.000Z");
        assert_eq!(order["card"]["id"], card_id.to_hex());
        assert_eq!(order["items"][0]["quantity"], 2);
        assert_eq!(
            order["_links"]["self"]["href"],
            format!("http://orders/orders/{id}")
        );
        assert!(order.get("_class").is_none());
    }

    #[tokio::test]
    async fn checkout_rejects_missing_or_out_of_scope_resource_links() {
        let app = router(test_app());
        for body in [
            json!({"customer": "http://user/customers/customer-id"}),
            json!({
                "customer": "http://example.com/customers/customer-id",
                "address": "http://user/addresses/address-id",
                "card": "http://user/cards/card-id",
                "items": "http://carts/carts/customer-id/items",
            }),
            json!({
                "customer": "http://user/customers/customer-id",
                "address": "http://user/addresses/address-id",
                "card": "http://user/cards/card-id",
                "items": "http://carts/carts/other-customer/items",
            }),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::post("/orders")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
        }
    }

    #[tokio::test]
    async fn search_discovery_keeps_legacy_hal_links() {
        let response = router(test_app())
            .oneshot(
                Request::get("/orders/search")
                    .header(header::HOST, "orders:8082")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], HAL);
        let body = to_bytes(response.into_body(), 2048).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            value["_links"]["findByCustomerId"]["href"],
            "http://orders:8082/orders/search/customerId{?custId}"
        );
    }
}
