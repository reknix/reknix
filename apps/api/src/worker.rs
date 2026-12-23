//! Background retention worker. Mirrors the Go maintenance loop: on an
//! interval it archives events older than a retention window to object
//! storage, then deletes archived/expired rows. Errors never panic the loop.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use sqlx::postgres::PgConnection;
use sqlx::{Connection, query_scalar};
use time::OffsetDateTime;
use time::format_description::FormatItem;
use time::macros::format_description;

use crate::archive::Archive;
use crate::config::DatabaseConfig;
use crate::store::AnalyticsStore;

/// One file of the archive: at most this many events, and about this many bytes
/// of params, because it is held in memory.
const BATCH: (i64, i64) = (10_000, 16 * 1024 * 1024);
/// Interval used when `Worker.interval` is zero (Go: `1h`).
const DEFAULT_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Go: `cutoff.Format("2006/01/02")` => `YYYY/MM/DD` in UTC.
const CUTOFF_DATE_FMT: &[FormatItem<'_>] = format_description!("[year]/[month]/[day]");

/// Advisory-lock key guarding the retention/archival sweep so that only one
/// API instance performs it when the service is scaled horizontally.
const LEADER_LOCK_KEY: i64 = 610_480_921;

/// Leader election through a session-level advisory lock. The lock lives as
/// long as the connection, so the connection is kept here.
pub struct Leader {
    dsn: String,
    held: Option<PgConnection>,
}

impl Leader {
    /// `dsn` must reach Postgres directly: a transaction-mode pooler cannot
    /// hold a session lock.
    pub fn new(dsn: impl Into<String>) -> Self {
        Self {
            dsn: dsn.into(),
            held: None,
        }
    }

    /// Whether this instance leads right now. Checks the connection that holds
    /// the lock, and tries to take the lock when there is none, so a follower
    /// takes over after the leader stops. Any database error means "no".
    pub async fn leads(&mut self) -> bool {
        if let Some(conn) = &mut self.held {
            if conn.ping().await.is_ok() {
                return true;
            }
            self.held = None;
            tracing::warn!("lost the leader connection; trying to take the lock again");
        }
        match self.try_lock().await {
            Ok(held) => {
                self.held = held;
                self.held.is_some()
            }
            Err(err) => {
                tracing::error!(%err, "leader election failed; maintenance skipped this time");
                false
            }
        }
    }

    async fn try_lock(&self) -> sqlx::Result<Option<PgConnection>> {
        let mut conn = PgConnection::connect(&self.dsn).await?;
        let locked: bool = query_scalar("SELECT pg_try_advisory_lock($1)")
            .bind(LEADER_LOCK_KEY)
            .fetch_one(&mut conn)
            .await?;
        if locked {
            tracing::info!("this instance runs the maintenance (advisory lock held)");
        }
        Ok(locked.then_some(conn))
    }
}

/// Maintenance loop: monthly partitions, archival and retention. Created per
/// process via [`Worker::new`]; run from [`Worker::spawn`]. Only the leader
/// does the work when several instances run.
pub struct Worker {
    store: Arc<AnalyticsStore>,
    archive: Arc<dyn Archive>,
    retention: Duration,
    interval: Duration,
    batch: (i64, i64),
    leader: Leader,
}

impl Worker {
    pub fn new(
        store: Arc<AnalyticsStore>,
        archive: Arc<dyn Archive>,
        retention: Duration,
        interval: Duration,
        db: &DatabaseConfig,
    ) -> Self {
        Self {
            store,
            archive,
            retention,
            interval,
            batch: BATCH,
            leader: Leader::new(db.migration_dsn()),
        }
    }

    /// Smaller files, for the tests.
    pub fn with_batch(mut self, rows: i64, bytes: i64) -> Self {
        self.batch = (rows, bytes);
        self
    }

    /// Spawns the maintenance loop and returns its join handle. Partitions are
    /// checked at once; the first prune happens one full period after start.
    /// The loop stops when the broadcast receiver reports shutdown.
    pub fn spawn(
        mut self,
        mut shutdown: tokio::sync::broadcast::Receiver<()>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let period = if self.interval.is_zero() {
                DEFAULT_INTERVAL
            } else {
                self.interval
            };
            let mut interval = tokio::time::interval(period);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut first = true;

            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        if self.leader.leads().await {
                            if let Err(err) = self.store.ensure_partitions().await {
                                tracing::error!(%err, "failed creating monthly partitions");
                            }
                            if !first {
                                self.prune().await;
                            }
                        }
                        first = false;
                    }
                    _ = shutdown.recv() => {
                        tracing::info!("maintenance worker shutting down");
                        break;
                    }
                }
            }
        })
    }

    /// One retention pass: archives and deletes everything old.
    pub async fn prune(&self) {
        if self.retention.is_zero() {
            return;
        }
        let cutoff = OffsetDateTime::now_utc()
            - time::Duration::try_from(self.retention)
                .expect("retention always fits in time::Duration");
        if let Err(err) = self.prune_events(cutoff).await {
            tracing::error!(err = %format!("{err:#}"), "failed deleting old events; trying again later");
        }
        match self.store.expire_sessions(cutoff.date()).await {
            Ok(0) => {}
            Ok(days) => tracing::info!(
                days,
                "saved the totals of old days and deleted their sessions"
            ),
            Err(err) => tracing::error!(%err, "failed deleting old sessions"),
        }
    }

    async fn prune_events(&self, cutoff: OffsetDateTime) -> anyhow::Result<()> {
        let keep = !self.archive.is_null();
        let mut removed = 0;
        if keep {
            loop {
                let (rows, bytes) = self.batch;
                let mut old = self.store.get_old_events(cutoff, rows, bytes).await?;
                let Some((first, time, last)) = old.span() else {
                    break;
                };
                let key = archive_key(cutoff, time, first, last);
                let jsonl = std::mem::take(&mut old.jsonl);
                self.archive
                    .archive(&key, jsonl)
                    .await
                    .with_context(|| format!("archive {key}"))?;
                removed += self.store.delete_events(&old).await?;
            }
        }
        // With an archive, a month that got a late event stays for the next run.
        let months = self.store.drop_months_before(cutoff, keep).await?;
        if !keep {
            removed = self.store.delete_events_before(cutoff).await?;
        }
        if removed > 0 || months > 0 {
            tracing::info!(removed, months, older_than = %cutoff, "deleted old events");
        }
        Ok(())
    }
}

/// The name of one file in the archive. After a failed delete, the next run
/// archives the same events again. The same first and last event then give the
/// same name, and the new file holds everything the old one did.
fn archive_key(cutoff: OffsetDateTime, last_time: OffsetDateTime, first: i64, last: i64) -> String {
    format!(
        "archive/{}/{}-{first}-{last}-events.jsonl",
        cutoff
            .format(CUTOFF_DATE_FMT)
            .expect("cutoff always formats as YYYY/MM/DD"),
        last_time.unix_timestamp()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::NullArchive;
    use time::macros::datetime;

    #[test]
    fn archive_key_names_the_day_and_the_events() {
        let cutoff = datetime!(2026-07-15 00:00:00 UTC);
        let last = OffsetDateTime::from_unix_timestamp(1_752_604_800).unwrap();
        assert_eq!(
            archive_key(cutoff, last, 7, 42),
            "archive/2026/07/15/1752604800-7-42-events.jsonl"
        );
    }

    #[test]
    fn null_archive_reports_is_null() {
        assert!(NullArchive.is_null());
    }
}
