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
use sqlx::{Connection, Postgres, Transaction, query};

use crate::config::DatabaseConfig;
pub use events::OldEvents;
use games::WriteKeys;

const ENSURE_PARTITIONS_SQL: &str = "SELECT analytics.create_event_partition(((now() AT TIME ZONE 'UTC')::date + make_interval(months => i))::date) FROM generate_series(0, 3) AS i";

/// Two dashboards at once. One page runs up to four queries together.
const READERS: u32 = 8;
/// How long a dashboard query may run.
pub const READ_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug)]
pub struct AnalyticsStore {
    pool: PgPool,
    /// For the dashboard. Its slow queries must not take the connections that
    /// games need.
    readers: PgPool,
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

        let readers = PgPoolOptions::default()
            .max_connections(READERS)
            .max_lifetime(cfg.conn_max_lifetime)
            .connect_lazy(&cfg.dsn)
            .context("read DATABASE_URL")?;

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
            readers,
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

    /// Starts a dashboard query. PostgreSQL itself stops it in time: when only
    /// the server gives up, the query keeps running. `SET LOCAL` also works
    /// through PgBouncer.
    async fn reader(&self) -> sqlx::Result<Transaction<'static, Postgres>> {
        let mut tx = self.readers.begin().await?;
        let limit = READ_TIMEOUT.as_millis().to_string();
        query("SELECT set_config('statement_timeout', $1, true)")
            .bind(limit)
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    /// Cheap liveness probe: a real round trip to Postgres. It answers fast,
    /// also when the database does not.
    pub async fn is_healthy(&self) -> bool {
        let ping = async { self.pool.acquire().await?.ping().await };
        matches!(
            tokio::time::timeout(Duration::from_secs(2), ping).await,
            Ok(Ok(()))
        )
    }
}
