//! Raw events: storing them, the newest ones, and the retention sweep.

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, query, query_as};
use time::OffsetDateTime;

use super::{AnalyticsStore, sessions};
use crate::model::Event;

/// Events, sessions and players in one statement: one trip to the database, and
/// all or nothing without a separate transaction. Players are only written when
/// they are new or on a new day; most batches change nothing there.
const RECORD_SQL: &str = "
WITH events AS (
    INSERT INTO analytics.events
        (game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at)
    SELECT $1, * FROM UNNEST($9::text[], $10::text[], $11::text[], $12::jsonb[], $13::text[], $14::text[], $15::text[], $16::text[], $17::timestamptz[])
), batch AS (
    SELECT * FROM UNNEST($2::text[], $3::text[], $4::timestamptz[], $5::timestamptz[], $6::int[], $7::text[], $8::text[])
        AS b(session_id, player_id, started_at, ended_at, events, platform, app_version)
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
)
INSERT INTO analytics.sessions AS s
    (game_id, session_id, player_id, started_at, ended_at, events, platform, app_version)
SELECT $1, * FROM batch
ON CONFLICT (game_id, session_id) DO UPDATE
SET started_at = LEAST(s.started_at, EXCLUDED.started_at),
    ended_at = GREATEST(s.ended_at, EXCLUDED.ended_at),
    events = s.events + EXCLUDED.events,
    player_id = COALESCE(NULLIF(s.player_id, ''), EXCLUDED.player_id),
    platform = COALESCE(NULLIF(s.platform, ''), EXCLUDED.platform),
    app_version = COALESCE(NULLIF(s.app_version, ''), EXCLUDED.app_version)";

const LATEST_EVENTS_SQL: &str = "SELECT game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at FROM analytics.events WHERE game_id = $1 ORDER BY created_at DESC LIMIT $2";
const OLD_EVENTS_SQL: &str = "SELECT game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at FROM analytics.events WHERE created_at < $1 ORDER BY created_at ASC LIMIT $2";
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

impl From<EventRow> for Event {
    fn from(row: EventRow) -> Self {
        Event {
            game_id: row.game_id,
            session_id: row.session_id,
            player_id: row.player_id,
            event_type: row.event_type,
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
    /// nothing, so a game can safely send a failed batch again.
    pub async fn insert_events(&self, game_id: &str, events: &[Event]) -> sqlx::Result<()> {
        fn column<'a, T: 'a, U>(
            rows: impl Iterator<Item = &'a T>,
            field: impl Fn(&'a T) -> U,
        ) -> Vec<U> {
            rows.map(field).collect()
        }
        let now = OffsetDateTime::now_utc();
        let no_params = Value::Object(Default::default());
        let sessions = sessions::group(events, now);
        query(RECORD_SQL)
            .bind(game_id)
            .bind(column(sessions.keys(), String::as_str))
            .bind(column(sessions.values(), |s| s.player_id))
            .bind(column(sessions.values(), |s| s.started_at))
            .bind(column(sessions.values(), |s| s.ended_at))
            .bind(column(sessions.values(), |s| s.events))
            .bind(column(sessions.values(), |s| s.platform))
            .bind(column(sessions.values(), |s| s.app_version))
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
            .execute(&self.pool)
            .await?;
        Ok(())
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

    /// The oldest events before `before`, oldest first (for the archive).
    pub async fn get_old_events(
        &self,
        before: OffsetDateTime,
        limit: i64,
    ) -> sqlx::Result<Vec<Event>> {
        let rows: Vec<EventRow> = query_as(OLD_EVENTS_SQL)
            .bind(before)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(Event::from).collect())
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
