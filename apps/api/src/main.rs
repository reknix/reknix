//! reknix — HTTP service entry point.
//!
//! Wires configuration, the Postgres store, optional S3 archival, the
//! retention worker and the HTTP router, then serves with graceful shutdown.
//! Mirrors `cmd/server/main.go` of the Go implementation.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::response::IntoResponse;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tower_http::catch_panic::CatchPanicLayer;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use reknix::archive::{Archive, NullArchive};
use reknix::config::{Config, StorageConfig};
use reknix::error::ApiError;
use reknix::handler::{AppState, Limits, router};
use reknix::metrics::Metrics;
use reknix::store::AnalyticsStore;
use reknix::worker::Worker;

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::from_env()?;
    init_tracing(&cfg);
    info!(port = cfg.server.port, "reknix starting");

    if !cfg.auth.api_key.is_empty() {
        info!(
            "API_KEY is set: it can write to every game. Remove it once each game has its own key"
        );
    }
    if cfg.auth.admin_key.is_empty() {
        warn!("ADMIN_KEY is not set: the dashboard and all read endpoints are closed");
    }

    let store = Arc::new(AnalyticsStore::connect(&cfg.database).await?);

    let archive: Arc<dyn Archive> = if cfg.storage.endpoint.is_empty() {
        Arc::new(NullArchive)
    } else {
        resolve_archive(&cfg.storage).await?
    };

    match cfg.database.event_retention_days {
        0 => info!("events are kept forever"),
        days if archive.is_null() => {
            info!(days, "older events are deleted, without an archive");
        }
        days => {
            info!(days, bucket = %cfg.storage.bucket, "older events are archived, then deleted")
        }
    }

    let (shutdown_tx, _) = broadcast::channel::<()>(2);

    let state = AppState {
        store: store.clone(),
        cfg: Arc::new(cfg.clone()),
        metrics: Metrics::new(),
        limits: Arc::new(Limits::new(&cfg.limits)),
    };

    let worker = Worker::new(
        store.clone(),
        archive,
        Duration::from_secs(cfg.database.event_retention_days as u64 * 24 * 60 * 60),
        Duration::ZERO,
        &cfg.database,
    );
    let worker_handle = worker.spawn(shutdown_tx.subscribe());

    let app = router(state).layer(CatchPanicLayer::custom(|_| {
        ApiError::internal().into_response()
    }));
    let listener = TcpListener::bind(("0.0.0.0", cfg.server.port)).await?;
    let addr = listener.local_addr()?;
    info!(addr = %addr, "listening");

    let signal_tx = shutdown_tx.clone();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        wait_for_shutdown_signal().await;
        let _ = signal_tx.send(());
    })
    .await?;

    let _ = worker_handle.await;
    info!("server stopped");
    Ok(())
}

/// Connects the archive. An error stops the start: without the archive, old
/// events would be deleted for good.
#[cfg(feature = "s3")]
async fn resolve_archive(cfg: &StorageConfig) -> anyhow::Result<Arc<dyn Archive>> {
    Ok(Arc::new(reknix::archive::S3Archive::new(cfg).await?))
}

#[cfg(not(feature = "s3"))]
#[allow(clippy::unused_async)]
async fn resolve_archive(_cfg: &StorageConfig) -> anyhow::Result<Arc<dyn Archive>> {
    anyhow::bail!("STORAGE_ENDPOINT is set, but this build has no 's3' feature")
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
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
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
