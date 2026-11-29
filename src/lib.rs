pub mod clients;
pub mod config;
pub mod db;
pub mod hal;
pub mod handlers;
pub mod metrics;
pub mod models;

use axum::routing::get;
use axum::Router;
use clients::UpstreamClients;
use config::Config;
use db::OrderStore;
use tower_http::trace::TraceLayer;

#[derive(Clone)]
pub struct AppState {
    pub store: OrderStore,
    pub clients: UpstreamClients,
    pub config: Config,
}

pub fn app_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(handlers::health))
        .route("/metrics", get(handlers::metrics_handler))
        .route("/orders", get(handlers::list_orders).post(handlers::create_order))
        .route("/orders/search", get(handlers::search_index))
        .route(
            "/orders/search/customerId",
            get(handlers::search_by_customer),
        )
        .route("/orders/:id", get(handlers::get_order))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

pub async fn build_state(config: Config) -> Result<AppState, db::DbError> {
    let store = OrderStore::connect(&config.mongo_uri).await?;
    let clients = UpstreamClients::new(config.http_timeout);
    Ok(AppState {
        store,
        clients,
        config,
    })
}
