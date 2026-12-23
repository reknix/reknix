//! PostgreSQL persistence. Each file adds the queries of one topic to
//! [`AnalyticsStore`]. All queries are checked at runtime (no `query!`
//! macros), so a build needs no database.

mod events;
mod games;
mod sessions;
mod stats;

use std::collections::HashSet;
use std::sync::RwLock;
use std::time::Duration;

use anyhow::Context;
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{Connection, query};

use crate::config::DatabaseConfig;
use games::WriteKeys;

const ENSURE_PARTITIONS_SQL: &str = "SELECT analytics.create_event_partition(((now() AT TIME ZONE 'UTC')::date + make_interval(months => i))::date) FROM generate_series(0, 3) AS i";

#[derive(Debug)]
pub struct AnalyticsStore {
    pool: PgPool,
    known_games: RwLock<HashSet<String>>,
    write_keys: tokio::sync::RwLock<WriteKeys>,
    /// Older events and sessions are deleted. 0 keeps them forever.
    retention_days: i64,
}

impl AnalyticsStore {
    /// Builds the pool, applies migrations and returns a ready store.
    pub async fn connect(cfg: &DatabaseConfig) -> anyhow::Result<Self> {
        let pool = PgPoolOptions::default()
            .max_connections(cfg.max_open_conns)
            .min_connections(cfg.max_idle_conns)
            .max_lifetime(cfg.conn_max_lifetime)
            .connect(&cfg.dsn)
            .await
            .context("connect to postgres")?;

        // Migrations need a direct connection: a pooler cannot hold their lock.
        let migration_pool = PgPoolOptions::default()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            .connect(cfg.migration_dsn())
            .await
            .context("connect to postgres for migrations")?;
        sqlx::migrate!("./migrations/unified")
            .run(&migration_pool)
            .await
            .context("apply database migrations")?;
        migration_pool.close().await;
        tracing::info!("connected to postgres; migrations applied");

        Ok(Self {
            pool,
            known_games: Default::default(),
            write_keys: Default::default(),
            retention_days: cfg.event_retention_days,
        })
    }

    /// Makes sure the current month and the next three have a partition.
    pub async fn ensure_partitions(&self) -> sqlx::Result<()> {
        query(ENSURE_PARTITIONS_SQL).execute(&self.pool).await?;
        Ok(())
    }

    /// Cheap liveness probe: a real round trip to Postgres.
    pub async fn is_healthy(&self) -> bool {
        match self.pool.acquire().await {
            Ok(mut connection) => connection.ping().await.is_ok(),
            Err(_) => false,
        }
    }
}
