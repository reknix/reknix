-- Games: game registry, metadata, configuration
-- Depends on: core

CREATE SCHEMA IF NOT EXISTS games;

CREATE TABLE IF NOT EXISTS games.game_registry (
    id              BIGSERIAL PRIMARY KEY,
    game_id         VARCHAR(64) NOT NULL UNIQUE,
    name            VARCHAR(128) NOT NULL DEFAULT '',
    description     TEXT DEFAULT '',
    category        VARCHAR(32) DEFAULT '',  -- e.g., 'action', 'rpg', 'strategy'
    status          VARCHAR(16) NOT NULL DEFAULT 'active',  -- active, deprecated, archived
    config          JSONB NOT NULL DEFAULT '{}',  -- game-specific config
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deprecated_at   TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_game_registry_status ON games.game_registry (status);
CREATE INDEX IF NOT EXISTS idx_game_registry_category ON games.game_registry (category);

-- Game-specific settings (feature flags, limits, etc)
CREATE TABLE IF NOT EXISTS games.game_settings (
    game_id     VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    key         VARCHAR(64) NOT NULL,
    value       JSONB NOT NULL,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (game_id, key)
);