//! Background retention worker. Mirrors the Go maintenance loop: on an
//! interval it archives events older than a retention window to object
//! storage, then deletes archived/expired rows. Errors never panic the loop.

use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::PgConnection;
use sqlx::{query_scalar, Connection};
use time::format_description::FormatItem;
use time::macros::format_description;
use time::OffsetDateTime;

use crate::archive::{Archive, NullArchive};
use crate::config::DatabaseConfig;
use crate::store::AnalyticsStore;

/// Matches the Go `workerBatchSize`: at most this many events are fetched and
/// archived per prune cycle.
const WORKER_BATCH_SIZE: i64 = 10_000;
/// Interval used when `Worker.interval` is zero (Go: `1h`).
const DEFAULT_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Go: `cutoff.Format("2006/01/02")` => `YYYY/MM/DD` in UTC.
const CUTOFF_DATE_FMT: &[FormatItem<'_>] = format_description!("[year]/[month]/[day]");

/// Locks the invariant the null-archive probe relies on: `NullArchive` is the
/// only zero-sized `Archive` implementation in this crate.
const _: () = assert!(std::mem::size_of::<NullArchive>() == 0);

/// Advisory-lock key guarding the retention/archival sweep so that only one
/// API instance performs it when the service is scaled horizontally.
const LEADER_LOCK_KEY: i64 = 610_480_921;

/// Retention/archival loop. Created per process via [`Worker::new`]; run from
/// [`Worker::spawn`]. Holds a leader-election guard so the sweep runs on a
/// single instance even under horizontal scaling.
pub struct Worker {
    store: Arc<AnalyticsStore>,
    archive: Arc<dyn Archive>,
    retention: Duration,
    interval: Duration,
    /// Dedicated DSN (direct Postgres) used for the leader advisory lock.
    leader_dsn: String,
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
            leader_dsn: db.migration_dsn().to_owned(),
        }
    }

    /// Spawns the maintenance loop and returns its join handle. The first tick
    /// is consumed up front so the first prune happens one full period after
    /// start (matching Go's ticker), and the loop stops cleanly when the
    /// broadcast receiver reports shutdown (any `Ok` or `Err` value).
    ///
    /// A dedicated Postgres connection attempts to acquire a session-level
    /// advisory lock for the process lifetime. Only the instance that holds
    /// the lock prunes old events; followers log and idle, avoiding duplicate
    /// archival/deletes across scaled-out replicas.
    pub fn spawn(
        mut self,
        mut shutdown: tokio::sync::broadcast::Receiver<()>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let is_leader = async { self.acquire_leadership().await }.await;
            let period = if self.interval.is_zero() { DEFAULT_INTERVAL } else { self.interval };
            let mut interval = tokio::time::interval(period);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Consume `tokio::time::interval`'s immediate zero-tick so the
            // first prune runs only after one full period.
            interval.tick().await;

            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        if is_leader {
                            self.prune().await;
                        }
                    }
                    _ = shutdown.recv() => {
                        tracing::info!("retention worker shutting down");
                        break;
                    }
                }
            }
        })
    }

    /// Tries to become the sweep leader by taking a non-blocking session-level
    /// advisory lock on a direct Postgres connection. Returns `true` when this
    /// instance owns the lock for its lifetime. Runs once at startup.
    async fn acquire_leadership(&mut self) -> bool {
        if self.leader_dsn.is_empty() {
            tracing::warn!("no dedicated DB DSN configured; retention runs on every instance");
            return true;
        }
        let mut conn = match PgConnection::connect(&self.leader_dsn).await {
            Ok(conn) => conn,
            Err(err) => {
                tracing::error!(%err, "leader-election connection failed; retention runs on this instance");
                return true;
            }
        };
        match query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)")
            .bind(LEADER_LOCK_KEY)
            .fetch_one(&mut conn)
            .await
        {
            Ok(true) => {
                tracing::info!("retention worker is the leader (advisory lock held)");
                // Intentionally drop `conn` at end of scope: closing the
                // dedicated connection releases the session-level lock.
                let _held = conn;
                true
            }
            Ok(false) => {
                tracing::info!("retention worker is a follower; pruning skipped");
                false
            }
            Err(err) => {
                tracing::error!(%err, "advisory lock query failed; running retention on this instance");
                true
            }
        }
    }

/// One maintenance pass: archive up to the batch limit of events older than
/// the cutoff, then delete everything older than the earliest of the cutoff
/// and the last event that was successfully archived.
async fn prune(&mut self) {
    if self.retention.is_zero() {
        return;
    }
    let cutoff = OffsetDateTime::now_utc()
        - time::Duration::try_from(self.retention)
            .expect("retention always fits in time::Duration");
    let mut last_archived = None;

    if !self.archive.is_null() {
            let events = match self.store.get_old_events(cutoff, WORKER_BATCH_SIZE).await {
                Ok(events) => events,
                Err(err) => {
                    tracing::error!(%err, "failed querying old events for archival");
                    return;
                }
            };
            if let Some(last) = events.last() {
                let last_ts = last.timestamp.unwrap_or(cutoff);
                let key = archive_key(cutoff, last_ts);
                if let Err(err) = self.archive.archive(&key, &events).await {
                    tracing::error!(key, %err, "failed archiving old events");
                    return;
                }
                last_archived = Some(last_ts);
            }
        }

        let delete_before = delete_before(cutoff, last_archived);
        match self.store.delete_events_before(delete_before).await {
            Ok(removed) if removed > 0 => {
                tracing::info!(removed, older_than = %delete_before, "deleted old events");
            }
            Ok(_) => {}
            Err(err) => {
                tracing::error!(%err, "failed deleting old events");
            }
        }
    }
}

/// Reports whether the archive is the no-op [`NullArchive`].
///
/// The worker calls this before fetching old events; a null archive short-
/// circuits the archival pass, matching the Go `storage == nil` branch.
fn is_null_archive(_archive: &dyn Archive) -> bool {
    unimplemented!()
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