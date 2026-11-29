use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::clients::{parse_id_from_href, ClientError};
use crate::db::DbError;
use crate::hal::{created_order, orders_collection, search_collection};
use crate::metrics::{HTTP_REQUESTS, ORDERS_CREATED};
use crate::models::{
    calculate_total, HealthCheck, HealthResponse, NewOrderRequest, PaymentRequest, Shipment,
    CustomerOrder,
};
use crate::AppState;

pub async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut db_status = "OK".to_string();
    if let Err(e) = state.store.ping().await {
        warn!("orders-db health check failed: {}", e);
        db_status = "err".to_string();
    }
    let body = HealthResponse {
        health: vec![
            HealthCheck {
                service: "orders".into(),
                status: "OK".into(),
                date: now.clone(),
            },
            HealthCheck {
                service: "orders-db".into(),
                status: db_status,
                date: now,
            },
        ],
    };
    (StatusCode::OK, Json(body))
}

pub async fn metrics_handler() -> impl IntoResponse {
    use prometheus::Encoder;
    let encoder = prometheus::TextEncoder::new();
    let metric_families = prometheus::gather();
    let mut buffer = Vec::new();
    if let Err(e) = encoder.encode(&metric_families, &mut buffer) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("metrics encode error: {}", e),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        buffer,
    )
        .into_response()
}

pub async fn list_orders(State(state): State<AppState>) -> impl IntoResponse {
    HTTP_REQUESTS.with_label_values(&["GET", "/orders"]).inc();
    match state.store.find_all().await {
        Ok(orders) => {
            let href = format!("{}/orders", state.config.self_base);
            Json(orders_collection(&orders, &state.config.self_base, &href)).into_response()
        }
        Err(e) => {
            error!("list orders failed: {}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response()
        }
    }
}

pub async fn get_order(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    HTTP_REQUESTS
        .with_label_values(&["GET", "/orders/{id}"])
        .inc();
    match state.store.find_by_id(&id).await {
        Ok(order) => Json(created_order(&order, &state.config.self_base)).into_response(),
        Err(DbError::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => {
            error!("get order failed: {}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CustomerSearchParams {
    #[serde(rename = "custId")]
    pub cust_id: Option<String>,
    pub sort: Option<String>,
}

pub async fn search_by_customer(
    State(state): State<AppState>,
    Query(params): Query<CustomerSearchParams>,
) -> impl IntoResponse {
    HTTP_REQUESTS
        .with_label_values(&["GET", "/orders/search/customerId"])
        .inc();
    let cust_id = match params.cust_id {
        Some(id) if !id.is_empty() => id,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "custId query parameter required"})),
            )
                .into_response();
        }
    };

    let sort_asc = params.sort.as_deref().map(|s| {
        // Spring Data: `sort=date` => ASC, `sort=date,desc` => DESC
        let parts: Vec<&str> = s.split(',').collect();
        match parts.as_slice() {
            [_, "desc"] | [_, "DESC"] => false,
            _ => true,
        }
    });

    match state.store.find_by_customer_id(&cust_id, sort_asc).await {
        Ok(orders) => {
            // Front-end treats 404 as "no orders"; return empty embedded list with 200 for
            // compatibility with HAL search, and 404 only when explicitly preferred.
            // Matching observed Sock Shop front-end: empty `_embedded` is fine; it also
            // accepts 404. Prefer 200 with empty list when none found (HAL search default).
            let self_href = format!(
                "{}/orders/search/customerId?custId={}",
                state.config.self_base, cust_id
            );
            Json(search_collection(
                &orders,
                &state.config.self_base,
                &self_href,
            ))
            .into_response()
        }
        Err(e) => {
            error!("search orders failed: {}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response()
        }
    }
}

pub async fn create_order(
    State(state): State<AppState>,
    Json(body): Json<NewOrderRequest>,
) -> Response {
    HTTP_REQUESTS.with_label_values(&["POST", "/orders"]).inc();

    let customer_url = match &body.customer {
        Some(u) if !u.is_empty() => u.clone(),
        _ => return not_acceptable("Invalid order request. Order requires customer, address, card and items."),
    };
    let address_url = match &body.address {
        Some(u) if !u.is_empty() => u.clone(),
        _ => return not_acceptable("Invalid order request. Order requires customer, address, card and items."),
    };
    let card_url = match &body.card {
        Some(u) if !u.is_empty() => u.clone(),
        _ => return not_acceptable("Invalid order request. Order requires customer, address, card and items."),
    };
    let items_url = match &body.items {
        Some(u) if !u.is_empty() => u.clone(),
        _ => return not_acceptable("Invalid order request. Order requires customer, address, card and items."),
    };

    // Parallel fetches of customer / address / card / items (matches Java AsyncGetService).
    let clients = state.clients.clone();
    let (address_res, customer_res, card_res, items_res) = tokio::join!(
        clients.get_address(&address_url),
        clients.get_customer(&customer_url),
        clients.get_card(&card_url),
        clients.get_items(&items_url),
    );

    let address = match address_res {
        Ok(a) => a,
        Err(e) => return upstream_failure("address", e),
    };
    let mut customer = match customer_res {
        Ok(c) => c,
        Err(e) => return upstream_failure("customer", e),
    };
    let card = match card_res {
        Ok(c) => c,
        Err(e) => return upstream_failure("card", e),
    };
    let items = match items_res {
        Ok(i) => i,
        Err(e) => return upstream_failure("items", e),
    };

    let amount = calculate_total(&items);

    // Payment authorisation
    let payment_req = PaymentRequest {
        address: address.clone(),
        card: card.clone(),
        customer: customer.clone(),
        amount,
    };
    info!("Sending payment request amount={}", amount);
    let payment = match state
        .clients
        .post_payment(&state.config.payment_uri(), &payment_req)
        .await
    {
        Ok(p) => p,
        Err(e) => {
            error!("payment call failed: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("Unable to create order due to unspecified IO error: {}", e)})),
            )
                .into_response();
        }
    };
    info!("Received payment response authorised={}", payment.authorised);
    if !payment.authorised {
        return not_acceptable(if payment.message.is_empty() {
            "Payment declined"
        } else {
            &payment.message
        });
    }

    // Derive customer id from URL (HAL self) or customer payload / request URI.
    let customer_id = customer
        .id
        .clone()
        .or_else(|| parse_id_from_href(&customer_url))
        .unwrap_or_else(|| parse_id_from_href(&customer_url).unwrap_or_default());
    if customer.id.is_none() {
        customer.id = Some(customer_id.clone());
    }

    let shipment_req = Shipment {
        id: Uuid::new_v4().to_string(),
        name: customer_id.clone(),
    };
    let shipment = match state
        .clients
        .post_shipping(&state.config.shipping_uri(), &shipment_req)
        .await
    {
        Ok(s) => s,
        Err(e) => {
            error!("shipping call failed: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("Unable to create order due to unspecified IO error: {}", e)})),
            )
                .into_response();
        }
    };

    let order = CustomerOrder {
        id: None,
        customer_id,
        customer,
        address,
        card,
        items,
        shipment,
        date: Utc::now(),
        total: amount,
    };

    match state.store.save(&order).await {
        Ok(saved) => {
            ORDERS_CREATED.inc();
            info!("Saved order id={:?}", saved.id);
            (
                StatusCode::CREATED,
                Json(created_order(&saved, &state.config.self_base)),
            )
                .into_response()
        }
        Err(e) => {
            error!("save order failed: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
                .into_response()
        }
    }
}

fn not_acceptable(msg: &str) -> Response {
    (
        StatusCode::NOT_ACCEPTABLE,
        Json(json!({"status_code": 406, "error": msg, "message": msg})),
    )
        .into_response()
}

fn upstream_failure(what: &str, err: ClientError) -> Response {
    error!("failed to fetch {}: {}", what, err);
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({
            "error": format!("Unable to create order due to timeout from one of the services: {}", err)
        })),
    )
        .into_response()
}

/// Catch-all for `/orders/search` index (optional HAL discovery).
pub async fn search_index(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "_links": {
            "customerId": {
                "href": format!(
                    "{}/orders/search/customerId{{?custId,sort}}",
                    state.config.self_base
                ),
                "templated": true
            }
        }
    }))
}
