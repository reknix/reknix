-- One row per play session, kept up to date while events arrive. Active players,
-- play time and returning players come from here, so the dashboard does not have
-- to count raw events.
-- Depends on: games, analytics, reporting

CREATE TABLE analytics.sessions (
    game_id      VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    session_id   TEXT NOT NULL,
    player_id    TEXT NOT NULL,
    started_at   TIMESTAMPTZ NOT NULL,
    ended_at     TIMESTAMPTZ NOT NULL,
    -- A session counts for the UTC day it started on.
    day          DATE NOT NULL GENERATED ALWAYS AS ((started_at AT TIME ZONE 'UTC')::date) STORED,
    events       INTEGER NOT NULL,
    platform     TEXT NOT NULL,
    app_version  TEXT NOT NULL,
    PRIMARY KEY (game_id, session_id)
) WITH (fillfactor = 90);  -- room to update a row in place while its session runs

INSERT INTO analytics.sessions (game_id, session_id, player_id, started_at, ended_at, events, platform, app_version)
SELECT game_id,
       COALESCE(NULLIF(session_id, ''), 'day:' || player_id || ':' || to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD')),
       COALESCE(MIN(NULLIF(player_id, '')), ''), MIN(created_at), MAX(created_at), COUNT(*), MAX(platform), MAX(app_version)
FROM analytics.events
WHERE created_at BETWEEN '2020-01-01Z' AND now() + interval '1 day'  -- not from a wrong clock
  AND (session_id <> '' OR player_id <> '')
GROUP BY 1, 2;

CREATE INDEX idx_sessions_day ON analytics.sessions (game_id, day, player_id);

-- Players keep only what "new" and "returning" need. The old columns were never
-- read, and every batch of events rewrote the row.
ALTER TABLE analytics.players RENAME TO players_old;
CREATE TABLE analytics.players (
    game_id    VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    player_id  TEXT NOT NULL,
    first_day  DATE NOT NULL,
    last_day   DATE NOT NULL,
    PRIMARY KEY (game_id, player_id)
);
INSERT INTO analytics.players
SELECT game_id, player_id, MIN(first_day), MAX(last_day)
FROM (
    SELECT game_id, player_id, day AS first_day, day AS last_day FROM analytics.sessions
    UNION ALL
    SELECT game_id, player_id, (first_seen AT TIME ZONE 'UTC')::date, (last_seen AT TIME ZONE 'UTC')::date
    FROM analytics.players_old
) seen
WHERE player_id <> ''
GROUP BY 1, 2;
DROP TABLE analytics.players_old;
CREATE INDEX idx_players_first_day ON analytics.players (game_id, first_day);

-- Totals of the days whose sessions were deleted, so history outlives the
-- player data.
CREATE TABLE reporting.days (
    game_id      VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    day          DATE NOT NULL,
    players      BIGINT NOT NULL,
    new_players  BIGINT NOT NULL,
    sessions     BIGINT NOT NULL,
    seconds      BIGINT NOT NULL,
    events       BIGINT NOT NULL,
    PRIMARY KEY (game_id, day)
);

-- Nothing ever wrote to these.
DROP TABLE reporting.daily_game_stats, reporting.hourly_game_stats, reporting.player_cohorts, reporting.funnel_stats;

-- Every event paid for these indexes and no query uses them.
DROP INDEX analytics.idx_events_session, analytics.idx_events_player, analytics.idx_events_type;
-- Finds expired events. It takes almost no space, because events arrive in time order.
CREATE INDEX idx_events_created ON analytics.events USING brin (created_at);
