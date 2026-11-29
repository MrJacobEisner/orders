use orders::config::Config;
use orders::downstream::Downstream;
use orders::mongo::MongoClient;
use orders::store::Store;
use orders::{router, AppState};
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let config = Config::from_env();
    let mongo = MongoClient::from_uri(&config.mongo_uri, config.mongo_timeout).unwrap_or_else(|e| {
        tracing::error!("invalid MongoDB configuration: {e}");
        std::process::exit(2);
    });
    let downstream = Downstream::new(
        config.payment_url.clone(),
        config.shipping_url.clone(),
        config.http_timeout,
        config.proxy.as_deref(),
    )
    .unwrap_or_else(|e| {
        tracing::error!("invalid HTTP client configuration: {e}");
        std::process::exit(2);
    });
    tracing::info!(
        mongo = %format!("{}/{}", mongo.address(), mongo.database()),
        payment = %config.payment_url,
        shipping = %config.shipping_url,
        timeout_secs = config.http_timeout.as_secs_f64(),
        "starting orders service"
    );

    let state = AppState::new(Store::Mongo(Arc::new(mongo)), downstream, config.service_name.clone());
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", config.port))
        .await
        .unwrap_or_else(|e| {
            tracing::error!("cannot bind port {}: {e}", config.port);
            std::process::exit(1);
        });
    tracing::info!("listening on {}", config.port);
    if let Err(e) = axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        tracing::error!("server error: {e}");
        std::process::exit(1);
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
