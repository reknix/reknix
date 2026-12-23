//! Play sessions: which events belong together, and what stays of old ones.

use std::collections::BTreeMap;

use sqlx::query;
use time::{Date, Duration, OffsetDateTime, UtcOffset};

use super::AnalyticsStore;
use crate::model::Event;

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
pub(super) struct Session<'a> {
    pub player_id: &'a str,
    pub started_at: OffsetDateTime,
    pub ended_at: OffsetDateTime,
    pub events: i32,
    pub platform: &'a str,
    pub app_version: &'a str,
    /// The highest event number, or 0 without numbers.
    pub last_seq: i32,
}

/// When an event took place, if it counts for a session: it needs a session or
/// a player, and a clock that is not far off.
fn time_in_session(event: &Event, now: OffsetDateTime) -> Option<OffsetDateTime> {
    let at = event.timestamp.unwrap_or(now).to_offset(UtcOffset::UTC);
    let somebody = !event.session_id.is_empty() || !event.player_id.is_empty();
    (somebody && at >= now - OLDEST && at <= now + NEWEST).then_some(at)
}

/// The number of an event in its session, or 0 when there is none to compare
/// it with. Such an event is always new.
pub(super) fn seq(event: &Event, now: OffsetDateTime) -> i32 {
    if event.session_id.is_empty() || time_in_session(event, now).is_none() {
        return 0;
    }
    event.seq.unwrap_or(0)
}

/// Groups events by session. A client without sessions gets one per player and
/// day; an event with neither belongs to no session. The map is sorted, so two batches never lock rows in opposite order.
pub(super) fn group(events: &[Event], now: OffsetDateTime) -> BTreeMap<String, Session<'_>> {
    let mut sessions = BTreeMap::new();
    for event in events {
        let Some(at) = time_in_session(event, now) else {
            continue;
        };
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
            last_seq: 0,
        });
        // The first events of a session may come before the game knows its player.
        fill(&mut session.player_id, &event.player_id);
        fill(
            &mut session.platform,
            event.platform.as_deref().unwrap_or(""),
        );
        fill(
            &mut session.app_version,
            event.app_version.as_deref().unwrap_or(""),
        );
        session.started_at = session.started_at.min(at);
        session.ended_at = session.ended_at.max(at);
        session.events += 1;
        session.last_seq = session.last_seq.max(seq(event, now));
    }
    sessions
}

fn fill<'a>(field: &mut &'a str, value: &'a str) {
    if field.is_empty() {
        *field = value;
    }
}

impl AnalyticsStore {
    /// Deletes the sessions and players of the days before `before`. The totals
    /// of each day stay.
    pub async fn expire_sessions(&self, before: Date) -> sqlx::Result<u64> {
        let mut tx = self.pool.begin().await?;
        let days = query(EXPIRE_SESSIONS_SQL)
            .bind(before)
            .execute(&mut *tx)
            .await?;
        query(EXPIRE_PLAYERS_SQL)
            .bind(before)
            .execute(&mut *tx)
            .await?;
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
        assert_eq!(
            (session.events, session.ended_at - session.started_at),
            (2, Duration::minutes(30))
        );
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
        assert_eq!(
            ids,
            ["day:p:2026-12-22", "day:p:2026-12-23", "day:q:2026-12-23"]
        );
    }

    #[test]
    fn a_player_known_later_belongs_to_the_whole_session() {
        let at = "2026-12-23T11:00:00Z";
        let events = events(&[("s", "", at), ("s", "p", at), ("", "", at)]);
        let sessions = group(&events, NOW);
        assert_eq!(
            (
                sessions.len(),
                sessions["s"].player_id,
                sessions["s"].events
            ),
            (1, "p", 2)
        );
    }

    #[test]
    fn only_events_of_a_session_have_a_number() {
        let at = "2026-12-23T11:00:00Z";
        let mut events = events(&[
            ("s", "p", at),
            ("s", "p", at),
            ("", "p", at),
            ("s", "p", "1970-01-01T00:00:00Z"),
        ]);
        for (event, number) in events.iter_mut().zip([7, 5, 8, 9]) {
            event.seq = Some(number);
        }
        let numbers: Vec<_> = events.iter().map(|event| seq(event, NOW)).collect();
        assert_eq!(numbers, [7, 5, 0, 0]);
        let sessions = group(&events, NOW);
        assert_eq!(sessions["s"].last_seq, 7);
        assert_eq!(sessions["day:p:2026-12-23"].last_seq, 0);
    }

    #[test]
    fn events_from_a_wrong_clock_make_no_session() {
        let events = events(&[
            ("a", "p", "1970-01-01T00:00:00Z"),
            ("b", "p", "2031-01-01T00:00:00Z"),
        ]);
        assert!(group(&events, NOW).is_empty());
    }
}
