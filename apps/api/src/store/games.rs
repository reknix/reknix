//! Games and the keys that let them write events.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use sqlx::{FromRow, query, query_as, query_scalar};
use time::OffsetDateTime;

use super::AnalyticsStore;
use crate::model::Game;

/// Registers a game row on first sight; refresh the `updated_at` bump.
const ENSURE_GAME_SQL: &str = "INSERT INTO games.game_registry (game_id) VALUES ($1) ON CONFLICT (game_id) DO UPDATE SET updated_at = now();";

const GAME_EXISTS_SQL: &str = "SELECT EXISTS (SELECT FROM games.game_registry WHERE game_id = $1)";

/// Lists all known games, newest first.
const LIST_GAMES_SQL: &str = "SELECT g.game_id, g.name, g.created_at, ARRAY(SELECT k.key::text FROM games.write_keys k WHERE k.game_id = g.game_id ORDER BY k.created_at) AS keys FROM games.game_registry g ORDER BY g.created_at DESC;";

const LIST_KEYS_SQL: &str = "SELECT key, game_id FROM games.write_keys;";
const CREATE_KEY_SQL: &str = "INSERT INTO games.write_keys (key, game_id) VALUES ($1, $2);";
const DELETE_KEY_SQL: &str = "DELETE FROM games.write_keys WHERE key = $1 AND game_id = $2;";

/// A row from the `games` table.
#[derive(Debug, FromRow)]
struct GameRow {
    game_id: String,
    name: String,
    created_at: OffsetDateTime,
    keys: Vec<String>,
}

/// Every game key, kept in memory because each request needs one.
#[derive(Debug, Default)]
pub(super) struct WriteKeys {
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
        let max = if game.is_some() {
            KEYS_MAX_AGE
        } else {
            KEYS_MIN_AGE
        };
        (age < max).then_some(game)
    }
}

impl AnalyticsStore {
    /// Whether the game is registered. Known ones are answered from memory.
    pub async fn game_exists(&self, game_id: &str) -> sqlx::Result<bool> {
        if self.knows(game_id) {
            return Ok(true);
        }
        let exists = query_scalar(GAME_EXISTS_SQL)
            .bind(game_id)
            .fetch_one(&self.pool)
            .await?;
        if exists {
            self.remember(game_id);
        }
        Ok(exists)
    }

    fn knows(&self, game_id: &str) -> bool {
        self.known_games
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(game_id)
    }

    fn remember(&self, game_id: &str) {
        self.known_games
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(game_id.to_owned());
    }

    /// Ensures the game exists on the hot path. After the first insert the
    /// game id is cached and no further writes hit the `games` row.
    pub async fn ensure_game(&self, game_id: &str) -> sqlx::Result<()> {
        if self.knows(game_id) {
            return Ok(());
        }
        query(ENSURE_GAME_SQL)
            .bind(game_id)
            .execute(&self.pool)
            .await?;
        self.remember(game_id);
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
        let rows = query_as::<_, (String, String)>(LIST_KEYS_SQL)
            .fetch_all(&self.pool)
            .await?;
        *keys = WriteKeys {
            games: rows.into_iter().collect(),
            loaded: Some(Instant::now()),
        };
        Ok(keys.games.get(key).cloned())
    }

    /// Adds a key to a game, and the game itself when it is new.
    pub async fn create_key(&self, game_id: &str) -> sqlx::Result<String> {
        let key = format!("game_{}", uuid::Uuid::new_v4().simple());
        self.ensure_game(game_id).await?;
        query(CREATE_KEY_SQL)
            .bind(&key)
            .bind(game_id)
            .execute(&self.pool)
            .await?;
        self.write_keys.write().await.loaded = None;
        Ok(key)
    }

    /// Returns whether the game had this key.
    pub async fn delete_key(&self, game_id: &str, key: &str) -> sqlx::Result<bool> {
        let done = query(DELETE_KEY_SQL)
            .bind(key)
            .bind(game_id)
            .execute(&self.pool)
            .await?;
        self.write_keys.write().await.loaded = None;
        Ok(done.rows_affected() > 0)
    }
}
