//! SW Analytics (Rust) — HTTP service entry point.
//!
//! Wires configuration, the Postgres store, optional S3 archival, the
//! retention worker and the HTTP router, then serves with graceful shutdown.
//! Mirrors `cmd/server/main.go` of the Go implementation.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use sw_analytics_rs::archive::{Archive, NullArchive};
use sw_analytics_rs::config::{Config, StorageConfig};
use sw_analytics_rs::handler::{AppState, Limits, PlayerUpdate, router, spawn_player_drain};
use sw_analytics_rs::metrics::Metrics;
use sw_analytics_rs::store::AnalyticsStore;
use sw_analytics_rs::worker::Worker;

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Buffer for the background player-profile upsert queue (Go: 4096).
const PLAYER_QUEUE: usize = 4096;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::from_env()?;
    init_tracing(&cfg);
    info!(port = cfg.server.port, "sw-analytics-rs starting");

    if !cfg.auth.api_key.is_empty() {
        info!("API_KEY is set: it can write to every game. Remove it once each game has its own key");
    }
    if cfg.auth.admin_key.is_empty() {
        warn!("ADMIN_KEY is not set: the dashboard and all read endpoints are closed");
    }

    let store = Arc::new(AnalyticsStore::connect(&cfg.database).await?);

    let archive: Arc<dyn Archive> = if cfg.storage.endpoint.is_empty() {
        Arc::new(NullArchive)
    } else {
        resolve_archive(&cfg.storage).await
    };

    let (shutdown_tx, _) = broadcast::channel::<()>(2);

    let (player_tx, player_rx) = mpsc::channel::<PlayerUpdate>(PLAYER_QUEUE);
    let metrics = Metrics::new();
    let state = AppState {
        store: store.clone(),
        cfg: Arc::new(cfg.clone()),
        metrics: metrics.clone(),
        limits: Arc::new(Limits::new(&cfg.limits)),
        player_tx,
    };
    let player_drain = spawn_player_drain(state.clone(), player_rx);

    let worker = Worker::new(
        store.clone(),
        archive,
        Duration::from_secs(cfg.database.event_retention_days as u64 * 24 * 60 * 60),
        Duration::ZERO,
        &cfg.database,
    );
    let worker_handle = worker.spawn(shutdown_tx.subscribe());

    let app = router(state)
        .layer(tower_http::catch_panic::CatchPanicLayer::new())
        .layer(tower_http::compression::CompressionLayer::new().gzip(true));
    let listener = TcpListener::bind(("0.0.0.0", cfg.server.port)).await?;
    let addr = listener.local_addr()?;
    info!(addr = %addr, "listening");

    let signal_tx = shutdown_tx.clone();
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            wait_for_shutdown_signal().await;
            let _ = signal_tx.send(());
        })
        .await?;

    info!("shutdown signal received; draining player queue");
    let _ = player_drain.await;
    let _ = worker_handle.await;
    info!("server stopped");
    Ok(())
}

/// Builds a lightweight S3 archiver when the feature is compiled in; warns and
/// falls back to the null archive when it cannot connect.
#[cfg(feature = "s3")]
async fn resolve_archive(cfg: &StorageConfig) -> Arc<dyn Archive> {
    use sw_analytics_rs::archive::S3Archive;
    match S3Archive::new(cfg).await {
        Ok(archive) => Arc::new(archive),
        Err(err) => {
            warn!(%err, "s3 storage unavailable; continuing without archival");
            Arc::new(NullArchive)
        }
    }
}

/// Without the `s3` feature the storage endpoint is never used.
#[cfg(not(feature = "s3"))]
async fn resolve_archive(_cfg: &StorageConfig) -> Arc<dyn Archive> {
    warn!("built without the 's3' feature; archival disabled");
    Arc::new(NullArchive)
}

/// Initializes the structured logger from `LOG_LEVEL` (default `info`).
fn init_tracing(cfg: &Config) {
    let filter = EnvFilter::try_new(&cfg.log.level).unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Resolves once on Ctrl-C or SIGTERM. Mirrors the Go signal handler.
async fn wait_for_shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}