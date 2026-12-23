//! Shared data structures for the analytics service. These types mirror the
//! Go implementation (internal/model/*.go) and are intentionally plain so they
//! can be produced by any game client (Godot, Unity, Unreal, web) and consumed
//! by the web dashboard.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use time::{Duration, OffsetDateTime, UtcOffset};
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

fn serialize_option_timestamp<S>(
    dt: &Option<OffsetDateTime>,
    serializer: S,
) -> Result<S::Ok, S::Error>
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
    /// The number of the event in its session: 1 or more, and rising. A number
    /// that is not above the last one was stored before, so it is skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 1)]
    pub seq: Option<i32>,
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
    #[serde(
        default,
        deserialize_with = "deserialize_timestamp",
        serialize_with = "serialize_option_timestamp",
        skip_serializing_if = "Option::is_none"
    )]
    pub timestamp: Option<OffsetDateTime>,
}

impl Event {
    /// Uses the server's time when the event has none, or one from a clock that
    /// is far ahead. Such an event would stay the newest one and never expire.
    pub fn normalize(&mut self, now: OffsetDateTime) {
        if self.timestamp.is_none_or(|at| at > now + MAX_AHEAD) {
            self.timestamp = Some(now);
        }
    }

    /// Whether every field fits its database column. Checked before the insert,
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
            && self.seq.is_none_or(|seq| seq > 0)
            && self.params.as_ref().is_none_or(|params| no_nul(params) && json_size(params) <= MAX_PARAMS_BYTES)
            // A browser drops these from an address, so the dashboard could not open them.
            && self.event_type != "."
            && self.event_type != ".."
            && self.timestamp.is_none_or(|at| at.checked_to_offset(UtcOffset::UTC).is_some_and(|at| at.year() > 0))
    }
}

/// Players' clocks are often a little wrong.
const MAX_AHEAD: Duration = Duration::days(1);
/// Keeps the event pages fast: they read thousands of events at once.
const MAX_PARAMS_BYTES: usize = 8 * 1024;

/// The size as JSON, counted without building the text.
fn json_size(value: &Value) -> usize {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, value).map_or(usize::MAX, |()| counter.0)
}

/// PostgreSQL's `jsonb` cannot store a NUL character.
fn no_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.contains('\0'),
        Value::Array(items) => items.iter().all(no_nul),
        Value::Object(map) => map
            .iter()
            .all(|(key, item)| !key.contains('\0') && no_nul(item)),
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

/// The players of one game, from `GET /api/v1/stats`. Days are UTC.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct GameStats {
    pub game_id: String,
    pub active_today: i64,
    pub active_7days: i64,
    pub active_30days: i64,
    /// Every day of the range, oldest first.
    pub daily_stats: Vec<DailyStat>,
    /// After 1, 3, 7, 14 and 30 days.
    pub retention: Vec<Retention>,
    /// The most common ones.
    pub platforms: Vec<PlayerShare>,
    pub app_versions: Vec<PlayerShare>,
    /// Days that sessions are kept. 0 keeps them forever.
    pub retention_days: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DailyStat {
    pub date: String,
    pub players: i64,
    /// Players seen for the first time.
    pub new_players: i64,
    pub sessions: i64,
    /// Play time of all sessions.
    pub seconds: i64,
    pub events: i64,
}

/// Of `players` who started, `returned` played again exactly `day` days later.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Retention {
    pub day: i32,
    pub players: i64,
    pub returned: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlayerShare {
    pub name: String,
    pub players: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EventTypeCount {
    pub event_type: String,
    pub count: i64,
}

/// One event type, from `GET /api/v1/games/{game_id}/event-types/{event_type}`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EventDetail {
    pub event_type: String,
    pub daily: Vec<DayCount>,
    /// How many events `params` is based on: the newest ones.
    pub sampled: usize,
    pub params: Vec<ParamSummary>,
    /// Days that events are kept. 0 keeps them forever.
    pub retention_days: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DayCount {
    pub date: String,
    pub count: i64,
}

/// What one param contains. Usually only one of the three is filled.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ParamSummary {
    pub name: String,
    pub numbers: Option<NumberSummary>,
    /// The most common texts or booleans, with how often they appear.
    pub values: Vec<NameCount>,
    /// For an object of numbers: the total of each key.
    pub totals: Vec<NameCount>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NumberSummary {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub median: f64,
    /// The size of each bucket. The last one also holds everything above it.
    pub step: f64,
    /// Every value is a whole number.
    pub whole: bool,
    pub buckets: Vec<Bucket>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Bucket {
    pub from: f64,
    pub count: i64,
    pub players: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NameCount {
    pub name: String,
    pub count: f64,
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
        Self {
            success: true,
            message: String::new(),
            data: Some(data.into()),
            error: String::new(),
        }
    }

    /// A bare success ("ok" message, no data).
    pub fn ok_only() -> Self {
        Self {
            success: true,
            message: String::new(),
            data: None,
            error: String::new(),
        }
    }

    /// An error response with a human-readable message.
    pub fn err(error: impl Into<String>) -> Self {
        Self {
            success: false,
            message: String::new(),
            data: None,
            error: error.into(),
        }
    }
}
