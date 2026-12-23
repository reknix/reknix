-- Keys that let one game write its events. They ship inside the game, so they
-- are not secret and are stored as they are. A game can have several: add a new
-- one, release an update, and delete the old one when few players still use it.
-- Depends on: games

CREATE TABLE games.write_keys (
    key         VARCHAR(64) PRIMARY KEY,
    game_id     VARCHAR(64) NOT NULL REFERENCES games.game_registry(game_id) ON DELETE CASCADE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_write_keys_game ON games.write_keys (game_id);
