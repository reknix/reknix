//! Shared data structures for the analytics service. These types mirror the
//! Go implementation (internal/model/*.go) and are intentionally plain so they
//! can be produced by any game client (Godot, Unity, Unreal, web) and consumed
//! by the web dashboard.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;

fn deserialize_timestamp<'de, D>(deserializer: D) -> Result<Option<OffsetDateTime>, D::Error>
where
    D: Deserializer<'de>,
{
    let s: Option<String> = Option::deserialize(deserializer)?;
    match s {
        Some(val) => {
            let dt = OffsetDateTime::parse(&val, &time::format_description::well_known::Rfc3339)
                .map_err(serde::de::Error::custom)?;
            Ok(Some(dt))
        }
        None => Ok(None),
    }
}

fn serialize_option_timestamp<S>(dt: &Option<OffsetDateTime>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    match dt {
        Some(val) => {
            let formatted = val
                .format(&time::format_description::well_known::Rfc3339)
                .map_err(serde::ser::Error::custom)?;
            serializer.serialize_some(&formatted)
        }
        None => serializer.serialize_none(),
    }
}

fn serialize_timestamp<S>(dt: &OffsetDateTime, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let formatted = dt
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(serde::ser::Error::custom)?;
    serializer.serialize_str(&formatted)
}

/// A single analytics event reported by a game client.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Event {
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub player_id: String,
    #[serde(default)]
    pub event_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, deserialize_with = "deserialize_timestamp", serialize_with = "serialize_option_timestamp", skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<OffsetDateTime>,
}

impl Event {
    /// Coerces empty optional fields and a missing timestamp to a concrete
    /// value. Mirrors the roll-down in the Go handler.
    pub fn normalize(&mut self, now: OffsetDateTime) {
        if self.timestamp.is_none() {
            self.timestamp = Some(now);
        }
    }

    /// Whether every field fits its database column. Checked before the COPY,
    /// because one bad event would otherwise fail the whole batch with a 500
    /// and the game would send it again forever.
    pub fn fits(&self) -> bool {
        let ok = |text: &str, max: usize| text.chars().count() <= max && !text.contains('\0');
        let opt = |text: &Option<String>, max| text.as_deref().is_none_or(|t| ok(t, max));
        !self.event_type.is_empty()
            && ok(&self.event_type, 64)
            && ok(&self.game_id, 64)
            && ok(&self.session_id, 128)
            && ok(&self.player_id, 128)
            && opt(&self.platform, 32)
            && opt(&self.app_version, 32)
            && opt(&self.os_version, 64)
            && opt(&self.country, 8)
            && self.params.as_ref().is_none_or(no_nul)
    }

    /// `params` defaults to `{}` when absent.
    pub fn params_or_default(&self) -> Value {
        self.params.clone().unwrap_or_else(|| Value::Object(Default::default()))
    }
}

/// PostgreSQL's `jsonb` cannot store a NUL character.
fn no_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.contains('\0'),
        Value::Array(items) => items.iter().all(no_nul),
        Value::Object(map) => map.iter().all(|(key, item)| !key.contains('\0') && no_nul(item)),
        _ => true,
    }
}

/// The request body accepted by `POST /api/v1/events`. Batch-level fields are
/// rolled down onto every event in the batch.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EventBatch {
    pub game_id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub player_id: String,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub os_version: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub events: Vec<Event>,
}

/// A registered game namespace.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Game {
    pub game_id: String,
    pub name: String,
    #[serde(serialize_with = "serialize_timestamp")]
    pub created_at: OffsetDateTime,
    /// Keys that can write events for this game.
    pub keys: Vec<String>,
}

/// The aggregated view returned by `GET /api/v1/stats`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct GameStats {
    pub game_id: String,
    pub total_events: i64,
    pub total_sessions: i64,
    pub total_players: i64,
    pub active_today: i64,
    pub active_7days: i64,
    pub active_30days: i64,
    pub events_by_type: Vec<EventTypeCount>,
    pub daily_stats: Vec<DailyStat>,
}

/// One entry in the per-event-type breakdown.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EventTypeCount {
    pub event_type: String,
    pub count: i64,
}

/// One day of aggregated activity.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DailyStat {
    pub date: String,
    pub events: i64,
    pub sessions: i64,
    pub players: i64,
}

/// The uniform API envelope used by every endpoint.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Response {
    pub success: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl Response {
    /// A successful response with JSON data.
    pub fn ok(data: impl Into<Value>) -> Self {
        Self { success: true, message: String::new(), data: Some(data.into()), error: String::new() }
    }

    /// A bare success ("ok" message, no data).
    pub fn ok_only() -> Self {
        Self { success: true, message: String::new(), data: None, error: String::new() }
    }

    /// An error response with a human-readable message.
    pub fn err(error: impl Into<String>) -> Self {
        Self { success: false, message: String::new(), data: None, error: error.into() }
    }
}