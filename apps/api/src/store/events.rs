//! Raw events: bulk insert, the newest ones, and the retention sweep.

use anyhow::Context;
use serde_json::Value;
use sqlx::{FromRow, query, query_as};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

use super::{AnalyticsStore, sessions};
use crate::model::Event;

/// Column order must match [`build_copy_rows`].
const COPY_EVENTS_SQL: &str = "COPY analytics.events (game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at) FROM STDIN";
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
    pub async fn insert_events(&self, game_id: &str, events: &[Event]) -> anyhow::Result<()> {
        let rows = build_copy_rows(events);
        let mut tx = self.pool.begin().await.context("begin")?;
        let mut copy = tx.copy_in_raw(COPY_EVENTS_SQL).await.context("start COPY FROM STDIN")?;
        copy.send(rows).await.context("stream copy data to postgres")?;
        copy.finish().await.context("finish COPY FROM STDIN")?;
        sessions::record(&mut tx, game_id, events).await.context("update sessions")?;
        tx.commit().await.context("commit")
    }

    /// The most recent events of a game, newest first.
    pub async fn get_latest_events(&self, game_id: &str, limit: i64) -> sqlx::Result<Vec<Event>> {
        let rows: Vec<EventRow> =
            query_as(LATEST_EVENTS_SQL).bind(game_id).bind(limit).fetch_all(&self.pool).await?;
        Ok(rows.into_iter().map(Event::from).collect())
    }

    /// The oldest events before `before`, oldest first (for the archive).
    pub async fn get_old_events(&self, before: OffsetDateTime, limit: i64) -> sqlx::Result<Vec<Event>> {
        let rows: Vec<EventRow> =
            query_as(OLD_EVENTS_SQL).bind(before).bind(limit).fetch_all(&self.pool).await?;
        Ok(rows.into_iter().map(Event::from).collect())
    }

    /// Deletes every event created strictly before `before`.
    pub async fn delete_events_before(&self, before: OffsetDateTime) -> sqlx::Result<u64> {
        let deleted = query(DELETE_EVENTS_BEFORE_SQL).bind(before).execute(&self.pool).await?;
        Ok(deleted.rows_affected())
    }
}

// PostgreSQL COPY text format

/// Applies COPY text escaping to `bytes`: `\` becomes `\\`, while literal
/// `\n`, `\r` and `\t` control characters become the two-character sequences
/// `\n`, `\r`, `\t`.
fn escape_copy(bytes: impl AsRef<[u8]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.as_ref().len());
    for &byte in bytes.as_ref() {
        match byte {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            other => out.push(other),
        }
    }
    out
}

/// Appends a single COPY field, escaped, followed by a tab or, for the last
/// column, a newline.
fn push_copy_field(buf: &mut Vec<u8>, field: impl AsRef<[u8]>, last: bool) {
    buf.extend_from_slice(&escape_copy(field));
    buf.push(if last { b'\n' } else { b'\t' });
}

/// Serializes events into the COPY text rows used by `COPY_EVENTS_SQL`.
fn build_copy_rows(events: &[Event]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(events.len() * 192);
    for event in events {
        let params = match &event.params {
            Some(params) => serde_json::to_vec(params).unwrap_or_else(|_| b"{}".to_vec()),
            None => b"{}".to_vec(),
        };
        let created_at = event
            .timestamp
            .unwrap_or_else(OffsetDateTime::now_utc)
            .to_offset(UtcOffset::UTC);
        let created_at = match created_at.format(&Rfc3339) {
            Ok(rendered) => rendered,
            Err(error) => {
                tracing::error!(%error, %created_at, "failed to format created_at; using epoch");
                "1970-01-01T00:00:00Z".to_owned()
            }
        };

        push_copy_field(&mut buf, &event.game_id, false);
        push_copy_field(&mut buf, &event.session_id, false);
        push_copy_field(&mut buf, &event.player_id, false);
        push_copy_field(&mut buf, &event.event_type, false);
        push_copy_field(&mut buf, &params, false);
        push_copy_field(&mut buf, event.platform.as_deref().unwrap_or(""), false);
        push_copy_field(&mut buf, event.app_version.as_deref().unwrap_or(""), false);
        push_copy_field(&mut buf, event.os_version.as_deref().unwrap_or(""), false);
        push_copy_field(&mut buf, event.country.as_deref().unwrap_or(""), false);
        push_copy_field(&mut buf, created_at, true);
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::datetime;

    #[test]
    fn escape_copy_escapes_backslash_and_control_characters() {
        assert_eq!(escape_copy(b"a\\b"), b"a\\\\b".to_vec());
        assert_eq!(escape_copy(b"line1\nline2"), b"line1\\nline2".to_vec());
        assert_eq!(
            escape_copy(b"carriage\rreturn"),
            b"carriage\\rreturn".to_vec()
        );
        assert_eq!(escape_copy(b"tab\there"), b"tab\\there".to_vec());
        assert_eq!(escape_copy(b"plain ascii 123"), b"plain ascii 123".to_vec());
    }

    #[test]
    fn params_or_default_is_empty_object_when_absent() {
        let event = Event {
            game_id: String::new(),
            session_id: String::new(),
            player_id: String::new(),
            event_type: String::new(),
            params: None,
            platform: None,
            app_version: None,
            os_version: None,
            country: None,
            timestamp: None,
        };
        assert_eq!(
            event.params_or_default(),
            Value::Object(serde_json::Map::new())
        );
    }

    #[test]
    fn build_copy_rows_produces_tab_separated_ten_column_rows() {
        let event = Event {
            game_id: "game_1".into(),
            session_id: "session\n1".into(),
            player_id: "player_1".into(),
            event_type: "level_up".into(),
            params: Some(json!({ "score": 10 })),
            platform: Some("web".into()),
            app_version: Some("1.2.3".into()),
            os_version: Some("Windows 11".into()),
            country: Some("US".into()),
            timestamp: Some(datetime!(2026-09-02 12:00:00 UTC)),
        };

        let line = String::from_utf8(build_copy_rows(std::slice::from_ref(&event))).unwrap();

        let expected = concat!(
            "game_1\tsession\\n1\tplayer_1\tlevel_up\t",
            "{\"score\":10}\tweb\t1.2.3\tWindows 11\tUS\t",
            "2026-09-02T12:00:00Z\n"
        );
        assert_eq!(line, expected);
        assert_eq!(line.matches('\t').count(), 9);
        assert_eq!(line.matches('\n').count(), 1);
    }
}
