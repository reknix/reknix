//! Play sessions and players, updated in the same transaction as the events.

use std::collections::BTreeMap;

use sqlx::{PgConnection, query};
use time::{Date, Duration, OffsetDateTime, UtcOffset};

use super::AnalyticsStore;
use crate::model::Event;

/// Players are only written when they are new or on a new day: most batches
/// change nothing there.
const RECORD_SQL: &str = "
WITH batch AS (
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

/// Deletes old sessions and keeps their totals, in one statement so that no
/// session is lost or counted twice.
const EXPIRE_SESSIONS_SQL: &str = "
WITH gone AS (DELETE FROM analytics.sessions WHERE day < $1 RETURNING *)
INSERT INTO reporting.days AS d (game_id, day, players, new_players, sessions, seconds, events)
SELECT g.game_id, g.day,
       COUNT(DISTINCT g.player_id) FILTER (WHERE g.player_id <> ''),
       (SELECT COUNT(*) FROM analytics.players p WHERE p.game_id = g.game_id AND p.first_day = g.day),
       COUNT(*),
       SUM(LEAST(EXTRACT(EPOCH FROM g.ended_at - g.started_at), 86400))::bigint,
       SUM(g.events)
FROM gone g GROUP BY g.game_id, g.day
ON CONFLICT (game_id, day) DO UPDATE
SET players = d.players + EXCLUDED.players, sessions = d.sessions + EXCLUDED.sessions,
    seconds = d.seconds + EXCLUDED.seconds, events = d.events + EXCLUDED.events";
const EXPIRE_PLAYERS_SQL: &str = "DELETE FROM analytics.players WHERE last_day < $1";

/// A device with a wrong clock must not create players in 1970 or 2099.
const OLDEST: Duration = Duration::days(90);
const NEWEST: Duration = Duration::days(1);

#[derive(Debug, PartialEq)]
struct Session<'a> {
    player_id: &'a str,
    started_at: OffsetDateTime,
    ended_at: OffsetDateTime,
    events: i32,
    platform: &'a str,
    app_version: &'a str,
}

/// Groups events by session. A client without sessions gets one per player and
/// day; an event with neither belongs to no session. The map is sorted, so two batches never lock rows in opposite order.
fn group(events: &[Event], now: OffsetDateTime) -> BTreeMap<String, Session<'_>> {
    let mut sessions = BTreeMap::new();
    for event in events {
        let at = event.timestamp.unwrap_or(now).to_offset(UtcOffset::UTC);
        let nobody = event.session_id.is_empty() && event.player_id.is_empty();
        if nobody || at < now - OLDEST || at > now + NEWEST {
            continue;
        }
        let id = if event.session_id.is_empty() {
            format!("day:{}:{}", event.player_id, at.date())
        } else {
            event.session_id.clone()
        };
        let session = sessions.entry(id).or_insert(Session {
            player_id: "",
            started_at: at,
            ended_at: at,
            events: 0,
            platform: "",
            app_version: "",
        });
        // The first events of a session may come before the game knows its player.
        fill(&mut session.player_id, &event.player_id);
        fill(&mut session.platform, event.platform.as_deref().unwrap_or(""));
        fill(&mut session.app_version, event.app_version.as_deref().unwrap_or(""));
        session.started_at = session.started_at.min(at);
        session.ended_at = session.ended_at.max(at);
        session.events += 1;
    }
    sessions
}

fn fill<'a>(field: &mut &'a str, value: &'a str) {
    if field.is_empty() {
        *field = value;
    }
}

pub(super) async fn record(db: &mut PgConnection, game_id: &str, events: &[Event]) -> sqlx::Result<()> {
    let sessions = group(events, OffsetDateTime::now_utc());
    if sessions.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = sessions.keys().map(String::as_str).collect();
    let rows = || sessions.values();
    query(RECORD_SQL)
        .bind(game_id)
        .bind(ids)
        .bind(rows().map(|s| s.player_id).collect::<Vec<_>>())
        .bind(rows().map(|s| s.started_at).collect::<Vec<_>>())
        .bind(rows().map(|s| s.ended_at).collect::<Vec<_>>())
        .bind(rows().map(|s| s.events).collect::<Vec<_>>())
        .bind(rows().map(|s| s.platform).collect::<Vec<_>>())
        .bind(rows().map(|s| s.app_version).collect::<Vec<_>>())
        .execute(db)
        .await?;
    Ok(())
}

impl AnalyticsStore {
    /// Deletes the sessions and players of the days before `before`. The totals
    /// of each day stay.
    pub async fn expire_sessions(&self, before: Date) -> sqlx::Result<u64> {
        let mut tx = self.pool.begin().await?;
        let days = query(EXPIRE_SESSIONS_SQL).bind(before).execute(&mut *tx).await?;
        query(EXPIRE_PLAYERS_SQL).bind(before).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(days.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::datetime;

    const NOW: OffsetDateTime = datetime!(2026-12-23 12:00 UTC);

    fn events(rows: &[(&str, &str, &str)]) -> Vec<Event> {
        rows.iter()
            .map(|(session, player, at)| {
                let event = json!({"event_type": "a", "session_id": session, "player_id": player, "timestamp": at});
                serde_json::from_value(event).unwrap()
            })
            .collect()
    }

    #[test]
    fn a_session_spans_its_events_in_any_order() {
        let events = events(&[
            ("s", "p", "2026-12-23T11:30:00Z"),
            ("s", "p", "2026-12-23T11:00:00Z"),
            ("other", "p", "2026-12-23T11:59:00Z"),
        ]);
        let sessions = group(&events, NOW);
        assert_eq!(sessions.len(), 2);
        let session = &sessions["s"];
        assert_eq!((session.events, session.ended_at - session.started_at), (2, Duration::minutes(30)));
    }

    #[test]
    fn without_a_session_id_each_player_gets_one_per_utc_day() {
        let events = events(&[
            ("", "p", "2026-12-22T23:59:00Z"),
            ("", "p", "2026-12-23T07:59:00+08:00"),
            ("", "p", "2026-12-23T08:00:00+08:00"),
            ("", "q", "2026-12-23T00:00:00Z"),
        ]);
        let ids: Vec<_> = group(&events, NOW).into_keys().collect();
        assert_eq!(ids, ["day:p:2026-12-22", "day:p:2026-12-23", "day:q:2026-12-23"]);
    }

    #[test]
    fn a_player_known_later_belongs_to_the_whole_session() {
        let at = "2026-12-23T11:00:00Z";
        let events = events(&[("s", "", at), ("s", "p", at), ("", "", at)]);
        let sessions = group(&events, NOW);
        assert_eq!((sessions.len(), sessions["s"].player_id, sessions["s"].events), (1, "p", 2));
    }

    #[test]
    fn events_from_a_wrong_clock_make_no_session() {
        let events = events(&[("a", "p", "1970-01-01T00:00:00Z"), ("b", "p", "2031-01-01T00:00:00Z")]);
        assert!(group(&events, NOW).is_empty());
    }
}
