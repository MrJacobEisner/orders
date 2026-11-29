use orders::{app_router, build_state, config::Config};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse().unwrap()))
        .init();

    // Tolerate JAVA_OPTS from legacy container entrypoints.
    let _ = std::env::var("JAVA_OPTS");

    let config = Config::from_env();
    tracing::info!(
        "starting orders service on :{} mongo={} payment={} shipping={}",
        config.port,
        config.mongo_uri,
        config.payment_uri(),
        config.shipping_uri()
    );

    let state = build_state(config.clone())
        .await
        .unwrap_or_else(|e| {
            tracing::error!("failed to connect to mongo: {}", e);
            std::process::exit(1);
        });

    let app = app_router(state);
    let addr = std::net::SocketAddr::from(([0, 0, 0, 0], config.port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| {
            tracing::error!("bind failed: {}", e);
            std::process::exit(1);
        });
    tracing::info!("listening on {}", addr);
    axum::serve(listener, app).await.expect("server error");
}
