//! PostgreSQL persistence layer for the analytics service.
//!
//! Every query here mirrors the SQL written in the Go implementation
//! (`internal/store/*.go`). Ingestion streams through `COPY FROM STDIN` for
//! throughput, and every read is a runtime [`sqlx::query_as`] statement
//! decoded into a small `FromRow` struct (no `query!` macros, so no database
//! connection is required at compile time).

use std::collections::{HashMap, HashSet};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use anyhow::Context;
use serde_json::Value;
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{Connection, FromRow, query, query_as, Row};
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime, UtcOffset};

use crate::config::DatabaseConfig;
use crate::model::{DailyStat, Event, EventTypeCount, Game, GameStats};

/// PostgreSQL-backed analytics store. Exposes the same operations as the Go
/// `AnalyticsStore` (connection, schema bootstrap, event ingestion and stats).
#[derive(Debug)]
pub struct AnalyticsStore {
    pool: PgPool,
    known_games: RwLock<HashSet<String>>,
    write_keys: tokio::sync::RwLock<WriteKeys>,
}

/// Every game key, kept in memory because each request needs one.
#[derive(Debug, Default)]
struct WriteKeys {
    games: HashMap<String, String>,
    loaded: Option<Instant>,
}

/// A key deleted through another instance keeps working for this long.
const KEYS_MAX_AGE: Duration = Duration::from_secs(30);
/// An unknown key may be new, so look again, but not for every bad request.
const KEYS_MIN_AGE: Duration = Duration::from_secs(1);

impl WriteKeys {
    /// The game of `key`, or `None` when the answer is too old to trust.
    fn find(&self, key: &str) -> Option<Option<String>> {
        let age = self.loaded?.elapsed();
        let game = self.games.get(key).cloned();
        let max = if game.is_some() { KEYS_MAX_AGE } else { KEYS_MIN_AGE };
        (age < max).then_some(game)
    }
}

// ---------------------------------------------------------------------------
// SQL statements (match the Go implementation exactly, including `;`)
// ---------------------------------------------------------------------------

/// Registers a game row on first sight; refresh the `updated_at` bump.
const ENSURE_GAME_SQL: &str = "INSERT INTO games.game_registry (game_id) VALUES ($1) ON CONFLICT (game_id) DO UPDATE SET updated_at = now();";

/// Lists all known games, newest first.
const LIST_GAMES_SQL: &str =
    "SELECT g.game_id, g.name, g.created_at, ARRAY(SELECT k.key::text FROM games.write_keys k WHERE k.game_id = g.game_id ORDER BY k.created_at) AS keys FROM games.game_registry g ORDER BY g.created_at DESC;";

const LIST_KEYS_SQL: &str = "SELECT key, game_id FROM games.write_keys;";
const CREATE_KEY_SQL: &str = "INSERT INTO games.write_keys (key, game_id) VALUES ($1, $2);";
const DELETE_KEY_SQL: &str = "DELETE FROM games.write_keys WHERE key = $1 AND game_id = $2;";

/// Bulk-ingest statement; column order must match the COPY buffer writer.
const COPY_EVENTS_SQL: &str = "COPY analytics.events (game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at) FROM STDIN;";

/// Creates or refreshes a player's device fingerprint.
const UPSERT_PLAYER_SQL: &str = "INSERT INTO analytics.players (game_id, player_id, platform, app_version) VALUES ($1, $2, $3, $4) ON CONFLICT (game_id, player_id) DO UPDATE SET last_seen = now(), platform = EXCLUDED.platform, app_version = EXCLUDED.app_version;";

const COUNT_TOTAL_EVENTS_SQL: &str = "SELECT COUNT(*)::bigint AS count FROM analytics.events WHERE game_id = $1;";
const COUNT_TOTAL_SESSIONS_SQL: &str =
    "SELECT COUNT(DISTINCT session_id)::bigint AS count FROM analytics.events WHERE game_id = $1;";
const COUNT_TOTAL_PLAYERS_SQL: &str =
    "SELECT COUNT(DISTINCT player_id)::bigint AS count FROM analytics.events WHERE game_id = $1 AND player_id <> '';";
const COUNT_ACTIVE_PLAYERS_SQL: &str = "SELECT COUNT(DISTINCT player_id)::bigint FROM analytics.events WHERE game_id = $1 AND player_id <> '' AND created_at >= now() - ($2::int * interval '1 day');";
const COUNT_EVENTS_BY_TYPE_SQL: &str = "SELECT event_type, COUNT(*)::bigint AS count FROM analytics.events WHERE game_id = $1 GROUP BY event_type ORDER BY count DESC;";
const LIST_DAILY_STATS_SQL: &str = "SELECT created_at::date AS date, COUNT(*)::bigint AS events, COUNT(DISTINCT session_id)::bigint AS sessions, COUNT(DISTINCT player_id)::bigint AS players FROM analytics.events WHERE game_id = $1 AND created_at >= now() - ($2::int * interval '1 day') GROUP BY created_at::date ORDER BY date ASC;";

const LATEST_EVENTS_SQL: &str = "SELECT id, game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at FROM analytics.events WHERE game_id = $1 ORDER BY created_at DESC LIMIT $2;";
const OLD_EVENTS_SQL: &str = "SELECT game_id, session_id, player_id, event_type, params, platform, app_version, os_version, country, created_at FROM analytics.events WHERE created_at < $1 ORDER BY created_at ASC LIMIT $2;";
const ENSURE_PARTITIONS_SQL: &str = "SELECT analytics.create_event_partition(((now() AT TIME ZONE 'UTC')::date + make_interval(months => i))::date) FROM generate_series(0, 3) AS i;";
const DELETE_EVENTS_BEFORE_SQL: &str = "DELETE FROM analytics.events WHERE created_at < $1;";

// ---------------------------------------------------------------------------
// Query row types
// ---------------------------------------------------------------------------

/// A row from the `games` table.
#[derive(Debug, FromRow)]
struct GameRow {
    game_id: String,
    name: String,
    created_at: OffsetDateTime,
    keys: Vec<String>,
}

/// A full event row including the surrogate `id`.
#[derive(Debug, FromRow)]
struct LatestEventRow {
    id: i64,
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

/// An event row selected without the surrogate `id` (retention sweep).
#[derive(Debug, FromRow)]
struct OldEventRow {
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

/// One row of the per-event-type breakdown.
#[derive(Debug, FromRow)]
struct EventTypeRow {
    event_type: String,
    count: i64,
}

/// One day of aggregated activity from `LIST_DAILY_STATS_SQL`.
#[derive(Debug, FromRow)]
struct DailyRow {
    date: Date,
    events: i64,
    sessions: i64,
    players: i64,
}

// ---------------------------------------------------------------------------
// Constructors and lifecycle
// ---------------------------------------------------------------------------

impl AnalyticsStore {
    /// Builds the pool, verifies connectivity, applies migrations and returns
    /// a ready store.
    pub async fn connect(cfg: &DatabaseConfig) -> anyhow::Result<Self> {
        let pool = PgPoolOptions::default()
            .max_connections(cfg.max_open_conns)
            .min_connections(cfg.max_idle_conns)
            .max_lifetime(cfg.conn_max_lifetime)
            .connect(&cfg.dsn)
            .await
            .context("connect to postgres")?;
        db_ping(&pool).await.context("ping postgres")?;

        // Run migrations using dedicated migration DSN (bypasses PgBouncer for DDL)
        let migration_dsn = cfg.migration_dsn();
        let migration_pool = PgPoolOptions::default()
            .max_connections(1)
            .connect(migration_dsn)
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
            known_games: RwLock::new(HashSet::new()),
            write_keys: Default::default(),
        })
    }

    /// Ensures the game exists on the hot path. After the first insert the
    /// game id is cached and no further writes hit the `games` row.
    pub async fn ensure_game(&self, game_id: &str) -> sqlx::Result<()> {
        if self
            .known_games
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(game_id)
        {
            return Ok(());
        }
        query(ENSURE_GAME_SQL)
            .bind(game_id)
            .execute(&self.pool)
            .await?;
        self.known_games
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(game_id.to_owned());
        Ok(())
    }

    /// Lists all known games, newest first.
    pub async fn list_games(&self) -> sqlx::Result<Vec<Game>> {
        let rows = query_as::<_, GameRow>(LIST_GAMES_SQL)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| Game {
                game_id: row.game_id,
                name: row.name,
                created_at: row.created_at,
                keys: row.keys,
            })
            .collect())
    }

    // -----------------------------------------------------------------------
    // Game keys
    // -----------------------------------------------------------------------

    /// The game that `key` can write to.
    pub async fn game_of_key(&self, key: &str) -> sqlx::Result<Option<String>> {
        if let Some(game) = self.write_keys.read().await.find(key) {
            return Ok(game);
        }
        // One request reloads while the others wait here for its answer.
        let mut keys = self.write_keys.write().await;
        if let Some(game) = keys.find(key) {
            return Ok(game);
        }
        let rows = query_as::<_, (String, String)>(LIST_KEYS_SQL).fetch_all(&self.pool).await?;
        *keys = WriteKeys { games: rows.into_iter().collect(), loaded: Some(Instant::now()) };
        Ok(keys.games.get(key).cloned())
    }

    /// Adds a key to a game, and the game itself when it is new.
    pub async fn create_key(&self, game_id: &str) -> sqlx::Result<String> {
        let key = format!("game_{}", uuid::Uuid::new_v4().simple());
        self.ensure_game(game_id).await?;
        query(CREATE_KEY_SQL).bind(&key).bind(game_id).execute(&self.pool).await?;
        self.write_keys.write().await.loaded = None;
        Ok(key)
    }

    /// Returns whether the game had this key.
    pub async fn delete_key(&self, game_id: &str, key: &str) -> sqlx::Result<bool> {
        let done = query(DELETE_KEY_SQL).bind(key).bind(game_id).execute(&self.pool).await?;
        self.write_keys.write().await.loaded = None;
        Ok(done.rows_affected() > 0)
    }

    // -----------------------------------------------------------------------
    // Ingestion
    // -----------------------------------------------------------------------

    /// Streams a batch of events to Postgres via a single `COPY FROM STDIN`.
    /// Returns the number of rows actually copied.
    pub async fn insert_events(&self, events: &[Event]) -> anyhow::Result<u64> {
        if events.is_empty() {
            return Ok(0);
        }
        let rows = build_copy_rows(events);
        tracing::debug!(count = events.len(), bytes = rows.len(), "copying events");
        let mut connection = self
            .pool
            .acquire()
            .await
            .context("acquire connection for copy")?;
        let mut copy = connection
            .copy_in_raw(COPY_EVENTS_SQL)
            .await
            .context("start COPY FROM STDIN")?;
        copy.send(rows.as_slice())
            .await
            .context("stream copy data to postgres")?;
        let copied = copy.finish().await.context("finish COPY FROM STDIN")?;
        tracing::debug!(%copied, "events copied");
        Ok(copied)
    }

    /// Creates or refreshes a player row.
    pub async fn upsert_player(
        &self,
        game_id: &str,
        player_id: &str,
        platform: &str,
        app_version: &str,
    ) -> sqlx::Result<()> {
        query(UPSERT_PLAYER_SQL)
            .bind(game_id)
            .bind(player_id)
            .bind(platform)
            .bind(app_version)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Reads
    // -----------------------------------------------------------------------

    /// Assembles the full stats view for a game.
    pub async fn get_stats(&self, game_id: &str, days: i64) -> anyhow::Result<GameStats> {
        let total_events: i64 = query(COUNT_TOTAL_EVENTS_SQL)
            .bind(game_id)
            .fetch_one(&self.pool)
            .await?
            .try_get::<i64, _>("count")?;
        let total_sessions: i64 = query(COUNT_TOTAL_SESSIONS_SQL)
            .bind(game_id)
            .fetch_one(&self.pool)
            .await?
            .try_get::<i64, _>("count")?;
        let total_players: i64 = query(COUNT_TOTAL_PLAYERS_SQL)
            .bind(game_id)
            .fetch_one(&self.pool)
            .await?
            .try_get::<i64, _>("count")?;

        let active_today = count_active(&self.pool, game_id, 1)
            .await
            .context("count active today")?;
        let active_7days = count_active(&self.pool, game_id, 7)
            .await
            .context("count active 7 days")?;
        let active_30days = count_active(&self.pool, game_id, 30)
            .await
            .context("count active 30 days")?;

        let event_rows = query_as::<_, EventTypeRow>(COUNT_EVENTS_BY_TYPE_SQL)
            .bind(game_id)
            .fetch_all(&self.pool)
            .await
            .context("count events by type")?;
        let events_by_type = event_rows
            .into_iter()
            .map(|row| EventTypeCount {
                event_type: row.event_type,
                count: row.count,
            })
            .collect();

        let daily_rows = query_as::<_, DailyRow>(LIST_DAILY_STATS_SQL)
            .bind(game_id)
            .bind(days)
            .fetch_all(&self.pool)
            .await
            .context("list daily stats")?;
        let daily_stats = daily_rows
            .into_iter()
            .map(|row| DailyStat {
                date: row.date.to_string(),
                events: row.events,
                sessions: row.sessions,
                players: row.players,
            })
            .collect();

        Ok(GameStats {
            game_id: game_id.to_owned(),
            total_events,
            total_sessions,
            total_players,
            active_today,
            active_7days,
            active_30days,
            events_by_type,
            daily_stats,
        })
    }

    /// Returns the most recent events for a game, newest first.
    pub async fn get_latest_events(&self, game_id: &str, limit: i64) -> sqlx::Result<Vec<Event>> {
        let rows = query_as::<_, LatestEventRow>(LATEST_EVENTS_SQL)
            .bind(game_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(Event::from).collect())
    }

    /// Returns the oldest events before `before`, oldest first (retention
    /// sweep input).
    pub async fn get_old_events(
        &self,
        before: OffsetDateTime,
        limit: i64,
    ) -> sqlx::Result<Vec<Event>> {
        let rows = query_as::<_, OldEventRow>(OLD_EVENTS_SQL)
            .bind(before)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(Event::from).collect())
    }

    // -----------------------------------------------------------------------
    // Maintenance
    // -----------------------------------------------------------------------

    /// Deletes every event created strictly before `before`.
    pub async fn delete_events_before(&self, before: OffsetDateTime) -> sqlx::Result<u64> {
        let deleted = query(DELETE_EVENTS_BEFORE_SQL)
            .bind(before)
            .execute(&self.pool)
            .await?;
        Ok(deleted.rows_affected())
    }

    /// Makes sure the current month and the next three have a partition.
    pub async fn ensure_partitions(&self) -> sqlx::Result<()> {
        query(ENSURE_PARTITIONS_SQL).execute(&self.pool).await?;
        Ok(())
    }

    /// Cheap liveness probe: a real round trip to Postgres.
    pub async fn is_healthy(&self) -> bool {
        db_ping(&self.pool).await.is_ok()
    }
}

// ---------------------------------------------------------------------------
// Mapping from row structs to the shared model
// ---------------------------------------------------------------------------

impl From<LatestEventRow> for Event {
    fn from(row: LatestEventRow) -> Self {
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

impl From<OldEventRow> for Event {
    fn from(row: OldEventRow) -> Self {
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

// ---------------------------------------------------------------------------
// COPY buffer writer (PostgreSQL COPY text format)
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Pings the database through a freshly acquired connection.
async fn db_ping(pool: &PgPool) -> sqlx::Result<()> {
    let mut connection = pool.acquire().await?;
    connection.ping().await
}

/// Runs the active-player count for a specific look-back window in days.
async fn count_active(pool: &PgPool, game_id: &str, days: i64) -> sqlx::Result<i64> {
    let (count,) = query_as::<_, (i64,)>(COUNT_ACTIVE_PLAYERS_SQL)
        .bind(game_id)
        .bind(days)
        .fetch_one(pool)
        .await?;
    Ok(count)
}

// ---------------------------------------------------------------------------
// Tests (pure logic, no database required)
// ---------------------------------------------------------------------------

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
