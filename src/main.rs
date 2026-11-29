use orders::app::{router, AppState};
use orders::config::{redact_credentials, Config};
use orders::mongo::{MongoClient, MongoUri};
use orders::services::Downstream;
use orders::store::MongoStore;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let config = Config::from_env();
    let uri = MongoUri::parse(&config.mongo_uri).unwrap_or_else(|e| panic!("{e}"));
    let store = MongoStore::new(MongoClient::new(uri));
    let downstream = Downstream::new(
        config.http_timeout,
        config.proxy.as_deref(),
        config.payment_uri(),
        config.shipping_uri(),
    );
    let state = AppState::new(&config, Arc::new(store), downstream);

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", config.port))
        .await
        .unwrap_or_else(|e| panic!("cannot listen on port {}: {e}", config.port));
    tracing::info!(port = config.port, mongo = %redact_credentials(&config.mongo_uri), "orders service started");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server error");
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
