//! Background retention worker. Mirrors the Go maintenance loop: on an
//! interval it archives events older than a retention window to object
//! storage, then deletes archived/expired rows. Errors never panic the loop.

use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::PgConnection;
use sqlx::{Connection, query_scalar};
use time::OffsetDateTime;
use time::format_description::FormatItem;
use time::macros::format_description;

use crate::archive::Archive;
use crate::config::DatabaseConfig;
use crate::store::AnalyticsStore;

/// Matches the Go `workerBatchSize`: at most this many events are fetched and
/// archived per prune cycle.
const WORKER_BATCH_SIZE: i64 = 10_000;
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
            leader: Leader::new(db.migration_dsn()),
        }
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

    /// One retention pass. Works in batches until nothing old is left, so a
    /// busy server does not fall behind.
    async fn prune(&self) {
        if self.retention.is_zero() {
            return;
        }
        let cutoff = OffsetDateTime::now_utc()
            - time::Duration::try_from(self.retention)
                .expect("retention always fits in time::Duration");
        while self.prune_batch(cutoff).await {}
        match self.store.expire_sessions(cutoff.date()).await {
            Ok(0) => {}
            Ok(days) => tracing::info!(
                days,
                "saved the totals of old days and deleted their sessions"
            ),
            Err(err) => tracing::error!(%err, "failed deleting old sessions"),
        }
    }

    /// Archives up to the batch limit of events older than the cutoff, then
    /// deletes everything older than the earliest of the cutoff and the last
    /// archived event. Returns whether another batch is waiting.
    async fn prune_batch(&self, cutoff: OffsetDateTime) -> bool {
        let mut last_archived = None;
        let mut full_batch = false;

        if !self.archive.is_null() {
            let events = match self.store.get_old_events(cutoff, WORKER_BATCH_SIZE).await {
                Ok(events) => events,
                Err(err) => {
                    tracing::error!(%err, "failed querying old events for archival");
                    return false;
                }
            };
            full_batch = events.len() as i64 == WORKER_BATCH_SIZE;
            if let Some(last) = events.last() {
                let last_ts = last.timestamp.unwrap_or(cutoff);
                let key = archive_key(cutoff, last_ts);
                if let Err(err) = self.archive.archive(&key, &events).await {
                    tracing::error!(key, %err, "failed archiving old events");
                    return false;
                }
                // Only a full batch can leave unarchived events behind.
                last_archived = full_batch.then_some(last_ts);
            }
        }

        let delete_before = delete_before(cutoff, last_archived);
        match self.store.delete_events_before(delete_before).await {
            Ok(removed) => {
                if removed > 0 {
                    tracing::info!(removed, older_than = %delete_before, "deleted old events");
                }
                full_batch && removed > 0
            }
            Err(err) => {
                tracing::error!(%err, "failed deleting old events");
                false
            }
        }
    }
}
/// The key given to the archive, matching Go's
/// `fmt.Sprintf("archive/%s/%d-events.jsonl", cutoff.Format("2006/01/02"),
/// last.Timestamp.Unix())`.
fn archive_key(cutoff: OffsetDateTime, last_ts: OffsetDateTime) -> String {
    format!(
        "archive/{}/{}-events.jsonl",
        cutoff
            .format(CUTOFF_DATE_FMT)
            .expect("cutoff always formats as YYYY/MM/DD"),
        last_ts.unix_timestamp()
    )
}

/// The delete watermark: the later (newer) of the cutoff and the timestamp of
/// the last archived event. When nothing was archived the full cutoff is used.
fn delete_before(cutoff: OffsetDateTime, last_archived: Option<OffsetDateTime>) -> OffsetDateTime {
    match last_archived {
        Some(last) if last < cutoff => last,
        _ => cutoff,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::NullArchive;
    use time::macros::datetime;

    #[test]
    fn archive_key_matches_go_format() {
        let cutoff = datetime!(2026-07-15 00:00:00 UTC);
        let last = OffsetDateTime::from_unix_timestamp(1_752_604_800).unwrap();
        assert_eq!(
            archive_key(cutoff, last),
            "archive/2026/07/15/1752604800-events.jsonl"
        );
    }

    #[test]
    fn delete_before_uses_cutoff_when_nothing_archived() {
        let cutoff = datetime!(2026-07-15 00:00:00 UTC);
        assert_eq!(delete_before(cutoff, None), cutoff);
    }

    #[test]
    fn delete_before_uses_last_archived_when_older_than_cutoff() {
        let cutoff = datetime!(2026-07-15 00:00:00 UTC);
        let older = datetime!(2026-07-10 00:00:00 UTC);
        let newer = datetime!(2026-07-20 00:00:00 UTC);
        assert_eq!(delete_before(cutoff, Some(older)), older);
        assert_eq!(delete_before(cutoff, Some(newer)), cutoff);
    }

    #[test]
    fn null_archive_reports_is_null() {
        assert!(NullArchive.is_null());
    }
}
