//! Raw events: storing them, the newest ones, and the retention sweep.

use futures_util::TryStreamExt;
use serde::Serialize;
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{AssertSqlSafe, FromRow, query, query_as, query_scalar};
use time::OffsetDateTime;

use super::{AnalyticsStore, sessions};
use crate::model::Event;

/// Events, sessions and players in one statement: one trip to the database, and
/// all or nothing without a separate transaction. Players are only written when
/// they are new or on a new day; most batches change nothing there.
///
/// The row of a session has the highest event number stored so far. Events up to
/// that number were sent again, so they are skipped. Two copies of a batch at the
/// same time wait for each other at that row, and `old` is what the first one left.
const RECORD_SQL: &str = "
WITH incoming AS (
    SELECT * FROM UNNEST($10::text[], $11::text[], $12::text[], $13::jsonb[], $14::text[], $15::text[], $16::text[], $17::text[], $18::timestamptz[], $19::int[])
        AS e(session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at, seq)
), batch AS (
    SELECT * FROM UNNEST($2::text[], $3::text[], $4::timestamptz[], $5::timestamptz[], $6::int[], $7::text[], $8::text[], $9::int[])
        AS b(session_id, player_id, started_at, ended_at, events, platform, app_version, last_seq)
), seen AS (
    SELECT player_id,
           MIN((started_at AT TIME ZONE 'UTC')::date) AS first_day,
           MAX((started_at AT TIME ZONE 'UTC')::date) AS last_day
    FROM batch WHERE player_id <> '' GROUP BY player_id
), players AS (
    INSERT INTO analytics.players AS p (game_id, player_id, first_day, last_day)
    SELECT $1, player_id, first_day, last_day FROM seen
    WHERE NOT EXISTS (
        SELECT FROM analytics.players k
        WHERE k.game_id = $1 AND k.player_id = seen.player_id
          AND k.first_day <= seen.first_day AND k.last_day >= seen.last_day
    )
    ORDER BY player_id
    ON CONFLICT (game_id, player_id) DO UPDATE
    SET first_day = LEAST(p.first_day, EXCLUDED.first_day), last_day = GREATEST(p.last_day, EXCLUDED.last_day)
), stored AS (
    INSERT INTO analytics.sessions AS s
        (game_id, session_id, player_id, started_at, ended_at, events, platform, app_version, last_seq)
    SELECT $1, * FROM batch
    ON CONFLICT (game_id, session_id) DO UPDATE
    SET started_at = LEAST(s.started_at, EXCLUDED.started_at),
        ended_at = GREATEST(s.ended_at, EXCLUDED.ended_at),
        events = s.events + EXCLUDED.events
            - (SELECT COUNT(*) FROM incoming i WHERE i.session_id = EXCLUDED.session_id AND i.seq BETWEEN 1 AND s.last_seq),
        player_id = COALESCE(NULLIF(s.player_id, ''), EXCLUDED.player_id),
        platform = COALESCE(NULLIF(s.platform, ''), EXCLUDED.platform),
        app_version = COALESCE(NULLIF(s.app_version, ''), EXCLUDED.app_version),
        last_seq = GREATEST(s.last_seq, EXCLUDED.last_seq)
    RETURNING session_id, old.last_seq
)
INSERT INTO analytics.events
    (game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at)
SELECT $1, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at
FROM incoming i
WHERE i.seq = 0 OR i.seq > COALESCE((SELECT last_seq FROM stored WHERE stored.session_id = i.session_id), 0)";

const LATEST_EVENTS_SQL: &str = "SELECT game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at FROM analytics.events WHERE game_id = $1 ORDER BY created_at DESC LIMIT $2";
/// The oldest events, at most $2 of them and $3 bytes of params, but at least one.
const OLD_EVENTS_SQL: &str = "
SELECT id, game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at
FROM (
    SELECT *, ROW_NUMBER() OVER oldest AS place, SUM(octet_length(params::text)) OVER oldest AS bytes
    FROM (SELECT * FROM analytics.events WHERE created_at < $1 ORDER BY created_at, id LIMIT $2) old
    WINDOW oldest AS (ORDER BY created_at, id)
) old WHERE place = 1 OR bytes <= $3 ORDER BY created_at, id";
/// The range lets PostgreSQL skip the other months.
const DELETE_EVENTS_SQL: &str = "
DELETE FROM analytics.events e USING UNNEST($1::bigint[], $2::timestamptz[]) AS old(id, created_at)
WHERE e.id = old.id AND e.created_at = old.created_at AND e.created_at BETWEEN $3 AND $4";
/// The months that ended before $1. The names come from `create_event_partition()`.
const EXPIRED_MONTHS_SQL: &str = r"
SELECT c.relname::text FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid
WHERE i.inhparent = 'analytics.events'::regclass AND CASE WHEN c.relname ~ '^events_\d{4}_\d{2}$'
    THEN (to_date(substr(c.relname, 8), 'YYYY_MM') + interval '1 month') AT TIME ZONE 'UTC' <= $1 ELSE false END
ORDER BY 1";
const DELETE_EVENTS_BEFORE_SQL: &str = "DELETE FROM analytics.events WHERE created_at < $1";

#[derive(Debug, FromRow)]
struct EventRow {
    game_id: String,
    session_id: String,
    player_id: String,
    event_type: String,
    params: Value,
    platform: String,
    app_version: String,
    os_version: String,
    country: String,
    created_at: OffsetDateTime,
}

#[derive(FromRow)]
struct OldEventRow {
    id: i64,
    #[sqlx(flatten)]
    event: EventRow,
}

/// One line of the archive. The id tells apart events that look the same, and
/// finds a line that was archived twice.
#[derive(Serialize)]
struct ArchivedEvent {
    id: i64,
    #[serde(flatten)]
    event: Event,
}

/// Old events, ready for the archive.
#[derive(Debug, Default)]
pub struct OldEvents {
    ids: Vec<i64>,
    times: Vec<OffsetDateTime>,
    /// One JSON object per line.
    pub jsonl: Vec<u8>,
}

impl OldEvents {
    /// The id of the first event, and the time and id of the last one.
    pub fn span(&self) -> Option<(i64, OffsetDateTime, i64)> {
        Some((*self.ids.first()?, *self.times.last()?, *self.ids.last()?))
    }
}

impl From<EventRow> for Event {
    fn from(row: EventRow) -> Self {
        Event {
            game_id: row.game_id,
            session_id: row.session_id,
            player_id: row.player_id,
            event_type: row.event_type,
            seq: None,
            params: Some(row.params),
            platform: optional_non_empty(row.platform),
            app_version: optional_non_empty(row.app_version),
            os_version: optional_non_empty(row.os_version),
            country: optional_non_empty(row.country),
            timestamp: Some(row.created_at),
        }
    }
}

/// Database columns default to `''`, not NULL; collapse those to `None`.
fn optional_non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

impl AnalyticsStore {
    /// Stores the events of one game and updates their sessions, all or
    /// nothing, so a game can safely send a failed batch again. Returns how many
    /// events were new.
    pub async fn insert_events(&self, game_id: &str, events: &[Event]) -> sqlx::Result<u64> {
        fn column<'a, T: 'a, U>(
            rows: impl Iterator<Item = &'a T>,
            field: impl Fn(&'a T) -> U,
        ) -> Vec<U> {
            rows.map(field).collect()
        }
        let now = OffsetDateTime::now_utc();
        let no_params = Value::Object(Default::default());
        let sessions = sessions::group(events, now);
        let stored = query(RECORD_SQL)
            .bind(game_id)
            .bind(column(sessions.keys(), String::as_str))
            .bind(column(sessions.values(), |s| s.player_id))
            .bind(column(sessions.values(), |s| s.started_at))
            .bind(column(sessions.values(), |s| s.ended_at))
            .bind(column(sessions.values(), |s| s.events))
            .bind(column(sessions.values(), |s| s.platform))
            .bind(column(sessions.values(), |s| s.app_version))
            .bind(column(sessions.values(), |s| s.last_seq))
            .bind(column(events.iter(), |e| e.session_id.as_str()))
            .bind(column(events.iter(), |e| e.player_id.as_str()))
            .bind(column(events.iter(), |e| e.event_type.as_str()))
            .bind(column(events.iter(), |e| {
                Json(e.params.as_ref().unwrap_or(&no_params))
            }))
            .bind(column(events.iter(), |e| {
                e.platform.as_deref().unwrap_or("")
            }))
            .bind(column(events.iter(), |e| {
                e.app_version.as_deref().unwrap_or("")
            }))
            .bind(column(events.iter(), |e| {
                e.os_version.as_deref().unwrap_or("")
            }))
            .bind(column(events.iter(), |e| {
                e.country.as_deref().unwrap_or("")
            }))
            .bind(column(events.iter(), |e| e.timestamp.unwrap_or(now)))
            .bind(column(events.iter(), |e| sessions::seq(e, now)))
            .execute(&self.pool)
            .await?;
        Ok(stored.rows_affected())
    }

    /// The most recent events of a game, newest first.
    pub async fn get_latest_events(&self, game_id: &str, limit: i64) -> sqlx::Result<Vec<Event>> {
        let mut tx = self.reader().await?;
        let rows: Vec<EventRow> = query_as(LATEST_EVENTS_SQL)
            .bind(game_id)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
        Ok(rows.into_iter().map(Event::from).collect())
    }

    /// The oldest events before `before`, at most `rows` of them and about
    /// `bytes` in size. Each one becomes text at once, because parsed params can
    /// take many times their size.
    pub async fn get_old_events(
        &self,
        before: OffsetDateTime,
        rows: i64,
        bytes: i64,
    ) -> anyhow::Result<OldEvents> {
        let mut old = OldEvents::default();
        let mut found = query_as::<_, OldEventRow>(OLD_EVENTS_SQL)
            .bind(before)
            .bind(rows)
            .bind(bytes)
            .fetch(&self.pool);
        while let Some(OldEventRow { id, event }) = found.try_next().await? {
            old.ids.push(id);
            old.times.push(event.created_at);
            let event = event.into();
            serde_json::to_writer(&mut old.jsonl, &ArchivedEvent { id, event })?;
            old.jsonl.push(b'\n');
        }
        Ok(old)
    }

    /// Deletes exactly these events. Others may have arrived since they were
    /// read, also with the same time.
    pub async fn delete_events(&self, old: &OldEvents) -> sqlx::Result<u64> {
        let (Some(first), Some(last)) = (old.times.first(), old.times.last()) else {
            return Ok(0);
        };
        let deleted = query(DELETE_EVENTS_SQL)
            .bind(&old.ids)
            .bind(&old.times)
            .bind(first)
            .bind(last)
            .execute(&self.pool)
            .await?;
        Ok(deleted.rows_affected())
    }

    /// Drops the partitions of months that ended before `before`, which is much
    /// cheaper than deleting their rows. With `only_empty`, a month that still
    /// has events stays.
    pub async fn drop_months_before(
        &self,
        before: OffsetDateTime,
        only_empty: bool,
    ) -> sqlx::Result<usize> {
        let months: Vec<String> = query_scalar(EXPIRED_MONTHS_SQL)
            .bind(before)
            .fetch_all(&self.pool)
            .await?;
        let mut dropped = 0;
        for month in months {
            let mut tx = self.pool.begin().await?;
            // Games wait while this waits, for example for a backup. Rather try
            // again at the next run.
            query("SET LOCAL lock_timeout = '2s'")
                .execute(&mut *tx)
                .await?;
            query("LOCK TABLE ONLY analytics.events IN ACCESS EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await?;
            // The name has only the characters that EXPIRED_MONTHS_SQL allows.
            let in_use = format!("SELECT EXISTS (SELECT FROM analytics.{month})");
            if only_empty
                && query_scalar(AssertSqlSafe(in_use))
                    .fetch_one(&mut *tx)
                    .await?
            {
                continue;
            }
            query(AssertSqlSafe(format!("DROP TABLE analytics.{month}")))
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            dropped += 1;
        }
        Ok(dropped)
    }

    /// Deletes every event created strictly before `before`.
    pub async fn delete_events_before(&self, before: OffsetDateTime) -> sqlx::Result<u64> {
        let deleted = query(DELETE_EVENTS_BEFORE_SQL)
            .bind(before)
            .execute(&self.pool)
            .await?;
        Ok(deleted.rows_affected())
    }
}
