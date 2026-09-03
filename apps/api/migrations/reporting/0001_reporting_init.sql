-- Reporting: pre-aggregated data, materialized views, rollups
-- Depends on: core, games, analytics

CREATE SCHEMA IF NOT EXISTS reporting;

-- Daily rollups per game (pre-computed for fast dashboards)
CREATE TABLE IF NOT EXISTS reporting.daily_game_stats (
    id                      BIGSERIAL PRIMARY KEY,
    game_id                 VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    date                    DATE NOT NULL,
    total_events            BIGINT NOT NULL DEFAULT 0,
    total_sessions          BIGINT NOT NULL DEFAULT 0,
    unique_players          BIGINT NOT NULL DEFAULT 0,
    new_players             BIGINT NOT NULL DEFAULT 0,
    returning_players       BIGINT NOT NULL DEFAULT 0,
    avg_session_duration    DOUBLE PRECISION NOT NULL DEFAULT 0,
    avg_events_per_session  DOUBLE PRECISION NOT NULL DEFAULT 0,
    by_event_type           JSONB NOT NULL DEFAULT '{}',  -- {"game_started": 100, "level_complete": 50}
    by_platform             JSONB NOT NULL DEFAULT '{}',
    by_country              JSONB NOT NULL DEFAULT '{}',
    by_app_version          JSONB NOT NULL DEFAULT '{}',
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (game_id, date)
);

CREATE INDEX IF NOT EXISTS idx_daily_stats_game_date ON reporting.daily_game_stats (game_id, date DESC);

-- Hourly rollups for real-time dashboards
CREATE TABLE IF NOT EXISTS reporting.hourly_game_stats (
    id                  BIGSERIAL PRIMARY KEY,
    game_id             VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    hour                TIMESTAMPTZ NOT NULL,
    total_events        BIGINT NOT NULL DEFAULT 0,
    total_sessions      BIGINT NOT NULL DEFAULT 0,
    unique_players      BIGINT NOT NULL DEFAULT 0,
    by_event_type       JSONB NOT NULL DEFAULT '{}',
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (game_id, hour)
);

CREATE INDEX IF NOT EXISTS idx_hourly_stats_game_hour ON reporting.hourly_game_stats (game_id, hour DESC);

-- Retention cohorts (cohort analysis)
CREATE TABLE IF NOT EXISTS reporting.player_cohorts (
    id                  BIGSERIAL PRIMARY KEY,
    game_id             VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    cohort_date         DATE NOT NULL,  -- first seen date
    period_days         INTEGER NOT NULL,  -- 1, 7, 30
    cohort_size         BIGINT NOT NULL DEFAULT 0,
    retained_count      BIGINT NOT NULL DEFAULT 0,
    retention_rate      DOUBLE PRECISION NOT NULL DEFAULT 0,
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (game_id, cohort_date, period_days)
);

-- Funnel analysis
CREATE TABLE IF NOT EXISTS reporting.funnel_stats (
    id                  BIGSERIAL PRIMARY KEY,
    game_id             VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    funnel_name         VARCHAR(64) NOT NULL,  -- e.g., "onboarding", "purchase"
    step_order          INTEGER NOT NULL,
    step_name           VARCHAR(64) NOT NULL,
    step_event_type     VARCHAR(64) NOT NULL,
    step_count          BIGINT NOT NULL DEFAULT 0,
    conversion_rate     DOUBLE PRECISION NOT NULL DEFAULT 0,
    date                DATE NOT NULL,
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (game_id, funnel_name, step_order, date)
);