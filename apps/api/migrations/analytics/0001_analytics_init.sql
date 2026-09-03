-- Analytics: event ingestion, players, raw data
-- Depends on: core, games

CREATE SCHEMA IF NOT EXISTS analytics;

-- Events: main fact table, partitioned by month for retention
CREATE TABLE IF NOT EXISTS analytics.events (
    id              BIGSERIAL,
    game_id         VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    session_id      VARCHAR(128) NOT NULL DEFAULT '',
    player_id       VARCHAR(128) NOT NULL DEFAULT '',
    event_type      VARCHAR(64) NOT NULL,
    params          JSONB NOT NULL DEFAULT '{}',
    platform        VARCHAR(32) NOT NULL DEFAULT '',
    app_version     VARCHAR(32) NOT NULL DEFAULT '',
    os_version      VARCHAR(64) NOT NULL DEFAULT '',
    country         VARCHAR(8)  NOT NULL DEFAULT '',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (id, created_at)
) PARTITION BY RANGE (created_at);

-- Monthly partitions (create for current + next 12 months)
-- Format: analytics.events_YYYY_MM
-- Automated by maintenance job; DDL here for reference:
-- CREATE TABLE analytics.events_2026_09 PARTITION OF analytics.events FOR VALUES FROM ('2026-09-01') TO ('2026-10-01');

-- Global indexes (will be partitioned)
CREATE INDEX IF NOT EXISTS idx_events_game_created ON analytics.events (game_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_events_game_type_time ON analytics.events (game_id, event_type, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_events_session ON analytics.events (session_id);
CREATE INDEX IF NOT EXISTS idx_events_player ON analytics.events (player_id) WHERE player_id <> '';
CREATE INDEX IF NOT EXISTS idx_events_type ON analytics.events (event_type);

-- Players: profile/device info
CREATE TABLE IF NOT EXISTS analytics.players (
    id                  BIGSERIAL PRIMARY KEY,
    game_id             VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    player_id           VARCHAR(128) NOT NULL,
    platform            VARCHAR(32) NOT NULL DEFAULT '',
    app_version         VARCHAR(32) NOT NULL DEFAULT '',
    os_version          VARCHAR(64) NOT NULL DEFAULT '',
    country             VARCHAR(8) NOT NULL DEFAULT '',
    first_seen          TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen           TIMESTAMPTZ NOT NULL DEFAULT now(),
    total_sessions      INTEGER NOT NULL DEFAULT 0,
    total_play_time     DOUBLE PRECISION NOT NULL DEFAULT 0,
    custom_attributes   JSONB NOT NULL DEFAULT '{}',
    UNIQUE (game_id, player_id)
);

CREATE INDEX IF NOT EXISTS idx_players_last_seen ON analytics.players (last_seen);
CREATE INDEX IF NOT EXISTS idx_players_platform ON analytics.players (platform);