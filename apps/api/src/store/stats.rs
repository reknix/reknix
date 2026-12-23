//! What the dashboard shows. Everything about players comes from sessions; only
//! the event pages read raw events.

use futures_util::TryStreamExt;
use serde_json::Value;
use sqlx::{FromRow, query_as};
use time::{Date, Duration, OffsetDateTime};

use super::AnalyticsStore;
use crate::insight::Summary;
use crate::model::{
    DailyStat, DayCount, EventDetail, EventTypeCount, GameStats, PlayerShare, Retention,
};

/// Saved totals cover the days whose sessions are deleted. A late event can add
/// a session to such a day until the next cleanup, so both are added up.
const DAYS_SQL: &str = "
WITH live AS (
    SELECT day,
           COUNT(DISTINCT player_id) FILTER (WHERE player_id <> '') AS players,
           COUNT(*) AS sessions,
           SUM(LEAST(EXTRACT(EPOCH FROM ended_at - started_at), 86400))::bigint AS seconds,
           SUM(events) AS events
    FROM analytics.sessions WHERE game_id = $1 AND day BETWEEN $2 AND $3 GROUP BY day
), new AS (
    SELECT first_day AS day, COUNT(*) AS players
    FROM analytics.players WHERE game_id = $1 AND first_day BETWEEN $2 AND $3 GROUP BY first_day
)
SELECT d.day,
       COALESCE(live.players, 0) + COALESCE(saved.players, 0) AS players,
       COALESCE(saved.new_players, new.players, 0) AS new_players,
       COALESCE(live.sessions, 0) + COALESCE(saved.sessions, 0) AS sessions,
       COALESCE(live.seconds, 0) + COALESCE(saved.seconds, 0) AS seconds,
       COALESCE(live.events, 0) + COALESCE(saved.events, 0) AS events
FROM (SELECT $2 + i AS day FROM generate_series(0, $3 - $2) AS i) d
LEFT JOIN live USING (day)
LEFT JOIN new USING (day)
LEFT JOIN reporting.days saved ON saved.game_id = $1 AND saved.day = d.day
ORDER BY d.day";

const ACTIVE_SQL: &str = "
SELECT COUNT(*) FILTER (WHERE last_day = $2), COUNT(*) FILTER (WHERE last_day > $2 - 7), COUNT(*)
FROM (
    SELECT MAX(day) AS last_day FROM analytics.sessions
    WHERE game_id = $1 AND day BETWEEN $2 - 29 AND $2 AND player_id <> '' GROUP BY player_id
) p";

/// Of the players who started on a day, how many played exactly n days later.
/// Counts only days that are over and whose sessions are still stored.
const RETENTION_SQL: &str = "
SELECT n.day, COUNT(p.player_id), COUNT(p.player_id) FILTER (WHERE EXISTS (
           SELECT FROM analytics.sessions s
           WHERE s.game_id = $1 AND s.day = p.first_day + n.day AND s.player_id = p.player_id))
FROM UNNEST(ARRAY[1, 3, 7, 14, 30]) AS n(day)
LEFT JOIN analytics.players p
    ON p.game_id = $1 AND p.first_day >= GREATEST($2 - $3 - n.day, $4) AND p.first_day < $2 - n.day
GROUP BY n.day ORDER BY n.day";

const SHARES_SQL: &str = "
SELECT of_platform, name, players FROM (
    SELECT GROUPING(platform) = 0 AS of_platform, COALESCE(platform, app_version) AS name,
           COUNT(DISTINCT player_id) AS players,
           ROW_NUMBER() OVER (PARTITION BY GROUPING(platform) ORDER BY COUNT(DISTINCT player_id) DESC) AS place
    FROM analytics.sessions WHERE game_id = $1 AND day BETWEEN $2 AND $3 AND player_id <> ''
    GROUP BY GROUPING SETS ((platform), (app_version))
) s WHERE place <= 8 ORDER BY players DESC, name";

const EVENT_TYPES_SQL: &str = "SELECT event_type, COUNT(*) AS count FROM analytics.events WHERE game_id = $1 AND created_at >= $2 AND created_at < $3 GROUP BY event_type ORDER BY count DESC, event_type LIMIT 100";
const EVENT_DAYS_SQL: &str = "
SELECT d.day, COALESCE(c.count, 0)
FROM (SELECT $3 + i AS day FROM generate_series(0, $4 - $3) AS i) d
LEFT JOIN (
    SELECT (created_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS count FROM analytics.events
    WHERE game_id = $1 AND event_type = $2
      AND created_at >= $3::timestamp AT TIME ZONE 'UTC' AND created_at < ($4 + 1)::timestamp AT TIME ZONE 'UTC'
    GROUP BY 1
) c USING (day) ORDER BY d.day";
const EVENT_SAMPLE_SQL: &str = "SELECT player_id, params FROM analytics.events WHERE game_id = $1 AND event_type = $2 AND created_at >= $3 AND created_at < $4 ORDER BY created_at DESC LIMIT $5";
/// Enough for a stable picture, and a fixed cost however big the game gets.
const EVENT_SAMPLE: i64 = 20_000;

#[derive(Debug, FromRow)]
struct DayRow {
    day: Date,
    players: i64,
    new_players: i64,
    sessions: i64,
    seconds: i64,
    events: i64,
}

/// The first and last UTC day of a range that ends today.
fn range(days: i64) -> (Date, Date) {
    let today = OffsetDateTime::now_utc().date();
    (today - Duration::days(days - 1), today)
}

/// The same range as moments. It ends, because an event from a wrong clock can
/// lie far in the future.
fn instants((from, today): (Date, Date)) -> (OffsetDateTime, OffsetDateTime) {
    (
        from.midnight().assume_utc(),
        today.midnight().assume_utc() + Duration::days(1),
    )
}

impl AnalyticsStore {
    pub async fn get_stats(&self, game_id: &str, days: i64) -> anyhow::Result<GameStats> {
        let (from, today) = range(days);
        let oldest = match self.retention_days {
            0 => Date::MIN.max(today - Duration::days(3650)),
            kept => today - Duration::days(kept),
        };
        let daily = async {
            let mut tx = self.reader().await?;
            query_as::<_, DayRow>(DAYS_SQL)
                .bind(game_id)
                .bind(from)
                .bind(today)
                .fetch_all(&mut *tx)
                .await
        };
        let active = async {
            let mut tx = self.reader().await?;
            query_as::<_, (i64, i64, i64)>(ACTIVE_SQL)
                .bind(game_id)
                .bind(today)
                .fetch_one(&mut *tx)
                .await
        };
        let retention = async {
            let mut tx = self.reader().await?;
            query_as::<_, (i32, i64, i64)>(RETENTION_SQL)
                .bind(game_id)
                .bind(today)
                .bind(days as i32)
                .bind(oldest)
                .fetch_all(&mut *tx)
                .await
        };
        let shares = async {
            let mut tx = self.reader().await?;
            query_as::<_, (bool, String, i64)>(SHARES_SQL)
                .bind(game_id)
                .bind(from)
                .bind(today)
                .fetch_all(&mut *tx)
                .await
        };
        let (daily, active, retention, shares) =
            tokio::try_join!(daily, active, retention, shares)?;

        let share = |of_platform: bool| {
            let rows = shares.iter().filter(|row| row.0 == of_platform);
            rows.map(|(_, name, players)| PlayerShare {
                name: name.clone(),
                players: *players,
            })
            .collect()
        };
        Ok(GameStats {
            game_id: game_id.to_owned(),
            active_today: active.0,
            active_7days: active.1,
            active_30days: active.2,
            retention_days: self.retention_days,
            platforms: share(true),
            app_versions: share(false),
            retention: retention
                .into_iter()
                .map(|(day, players, returned)| Retention {
                    day,
                    players,
                    returned,
                })
                .collect(),
            daily_stats: daily
                .into_iter()
                .map(|row| DailyStat {
                    date: row.day.to_string(),
                    players: row.players,
                    new_players: row.new_players,
                    sessions: row.sessions,
                    seconds: row.seconds,
                    events: row.events,
                })
                .collect(),
        })
    }

    /// Event types by how often they happened, most common first.
    pub async fn get_event_types(
        &self,
        game_id: &str,
        days: i64,
    ) -> sqlx::Result<Vec<EventTypeCount>> {
        let (from, until) = instants(range(days));
        let mut tx = self.reader().await?;
        let rows: Vec<(String, i64)> = query_as(EVENT_TYPES_SQL)
            .bind(game_id)
            .bind(from)
            .bind(until)
            .fetch_all(&mut *tx)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(event_type, count)| EventTypeCount { event_type, count })
            .collect())
    }

    /// One event type: how often per day, and what its params contain.
    pub async fn get_event_detail(
        &self,
        game_id: &str,
        event_type: &str,
        days: i64,
    ) -> sqlx::Result<EventDetail> {
        let (from, today) = range(days);
        let (start, end) = instants((from, today));
        let daily = async {
            let mut tx = self.reader().await?;
            query_as::<_, (Date, i64)>(EVENT_DAYS_SQL)
                .bind(game_id)
                .bind(event_type)
                .bind(from)
                .bind(today)
                .fetch_all(&mut *tx)
                .await
        };
        let summary = async {
            let mut summary = Summary::default();
            let mut tx = self.reader().await?;
            let mut rows = query_as::<_, (String, Value)>(EVENT_SAMPLE_SQL)
                .bind(game_id)
                .bind(event_type)
                .bind(start)
                .bind(end)
                .bind(EVENT_SAMPLE)
                .fetch(&mut *tx);
            while let Some((player_id, params)) = rows.try_next().await? {
                summary.add(player_id, &params);
            }
            Ok(summary)
        };
        let (daily, summary) = tokio::try_join!(daily, summary)?;
        Ok(EventDetail {
            event_type: event_type.to_owned(),
            daily: daily
                .into_iter()
                .map(|(day, count)| DayCount {
                    date: day.to_string(),
                    count,
                })
                .collect(),
            sampled: summary.events(),
            params: summary.finish(),
            retention_days: self.retention_days,
        })
    }
}
