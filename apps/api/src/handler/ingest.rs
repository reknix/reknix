//! `POST /events`, the only endpoint games call.

use std::net::{IpAddr, SocketAddr};
use std::sync::Once;
use std::time::Instant;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use subtle::ConstantTimeEq;
use time::OffsetDateTime;

use super::AppState;
use crate::config::LimitConfig;
use crate::error::{
    ApiError, EMPTY_EVENTS, INVALID_BODY, INVALID_FIELD, MISSING_GAME_ID, TOO_MANY_EVENTS,
    TOO_MUCH_DATA, UNAUTHORIZED, WRONG_GAME,
};
use crate::limit::{DAY, HOUR, Limiter, MINUTE, network};
use crate::model::{Event, EventBatch, Response as Envelope};

/// An event takes at least this much room in the database, however short it is.
const MIN_EVENT_KB: f64 = 0.5;
/// Games that `API_KEY` may add per hour. It ships inside games, so anyone can
/// use it to invent names.
const NEW_GAMES_PER_HOUR: f64 = 20.0;

/// How much each address and each game may still send, in KB.
#[derive(Debug)]
pub struct Limits {
    ip: Limiter<IpAddr>,
    game: Limiter<String>,
    game_day: Limiter<String>,
    new_games: Limiter<()>,
}

impl Limits {
    pub fn new(cfg: &LimitConfig) -> Self {
        Self {
            ip: Limiter::new(cfg.ip_kb.into(), MINUTE),
            game: Limiter::new(cfg.game_kb.into(), MINUTE),
            game_day: Limiter::new(f64::from(cfg.game_mb_per_day) * 1024.0, DAY),
            new_games: Limiter::new(NEW_GAMES_PER_HOUR, HOUR),
        }
    }
}

/// The player's address. A proxy adds the address it saw at the end of
/// `X-Forwarded-For`; anything before that comes from the player. With two
/// proxies that is the first proxy, so its own header can be used instead.
fn client_ip(headers: &HeaderMap, peer: Option<IpAddr>, cfg: &LimitConfig) -> Option<IpAddr> {
    if let Some(name) = &cfg.client_ip_header
        && let Some(ip) = headers
            .get(name)
            .and_then(|value| value.to_str().ok()?.trim().parse().ok())
    {
        return Some(ip);
    }
    let forwarded = headers.get_all("x-forwarded-for").iter().next_back();
    if cfg.trust_proxy {
        let last = forwarded
            .and_then(|value| value.to_str().ok()?.rsplit(',').next()?.trim().parse().ok());
        return last.or(peer);
    }
    if forwarded.is_some() {
        static WARN: Once = Once::new();
        WARN.call_once(|| {
            tracing::warn!("requests come through a proxy: set TRUST_PROXY=true, or all players share one limit");
        });
    }
    peer
}

fn too_much_data(wait: u64) -> Response {
    ([(header::RETRY_AFTER, wait.to_string())], TOO_MUCH_DATA).into_response()
}

/// The `data` of an accepted batch, for the API spec. Counts events that were
/// stored before too: the game can forget all of them.
#[derive(utoipa::ToSchema)]
pub struct Accepted {
    pub accepted: usize,
}

/// Ingests one event batch. Enforces the configured body budget (in lieu of a
/// statically-known `DefaultBodyLimit`), parses and validates the payload,
/// rolls batch defaults down onto each event, then stores them.
#[utoipa::path(
    post,
    path = "/api/v1/events",
    tag = "events",
    request_body = EventBatch,
    responses(
        (status = 200, description = "Events accepted", body = Accepted),
        (status = 400, description = "Invalid body or missing fields", body = Envelope),
        (status = 401, description = "Game key missing or wrong", body = Envelope),
        (status = 403, description = "The key belongs to another game", body = Envelope),
        (status = 413, description = "Payload too large", body = Envelope),
        (status = 429, description = "Too much data, wait for Retry-After seconds", body = Envelope),
        (status = 500, description = "The database failed", body = Envelope),
        (status = 504, description = "Took too long, no body")
    ),
    security(
        ("x_game_key" = [])
    )
)]
pub async fn ingest_events(State(state): State<AppState>, req: axum::extract::Request) -> Response {
    // Check the key first (before consuming the body)
    let key = req
        .headers()
        .get("x-game-key")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let shared = state.cfg.auth.api_key.as_bytes();
    let key_game = if !shared.is_empty() && bool::from(key.as_bytes().ct_eq(shared)) {
        None
    } else {
        match state.store.game_of_key(key).await {
            Ok(Some(game_id)) => Some(game_id),
            Ok(None) => return UNAUTHORIZED.into_response(),
            Err(err) => {
                tracing::error!(%err, "failed to check a game key");
                return ApiError::internal().into_response();
            }
        }
    };
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip());
    let ip = client_ip(req.headers(), peer, &state.cfg.limits);

    // Extract body after auth check
    let Ok(body) = axum::body::to_bytes(req.into_body(), state.cfg.server.max_body_bytes).await
    else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(Envelope::err("request body too large")),
        )
            .into_response();
    };

    if body.len() > state.cfg.server.max_body_bytes {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(Envelope::err("request body too large")),
        )
            .into_response();
    }
    // Small requests cost work too, so each counts as at least 1 KB.
    let kb = (body.len() as f64 / 1024.0).max(1.0);
    if let Some(ip) = ip
        && let Err(wait) = state.limits.ip.take(network(ip), kb, Instant::now())
    {
        return too_much_data(wait);
    }
    let Ok(mut batch) = serde_json::from_slice::<EventBatch>(&body) else {
        return INVALID_BODY.into_response();
    };
    if batch.game_id.is_empty() {
        return MISSING_GAME_ID.into_response();
    }
    if key_game
        .as_ref()
        .is_some_and(|game_id| *game_id != batch.game_id)
    {
        return WRONG_GAME.into_response();
    }
    if batch.events.is_empty() {
        return EMPTY_EVENTS.into_response();
    }
    if batch.events.len() > 100 {
        return TOO_MANY_EVENTS.into_response();
    }

    roll_down(&mut batch, OffsetDateTime::now_utc());
    if !batch.events.iter().all(Event::fits) {
        return INVALID_FIELD.into_response();
    }
    let accepted = batch.events.len();
    let cost = kb.max(accepted as f64 * MIN_EVENT_KB);
    if let Some(ip) = ip
        && let Err(wait) = state.limits.ip.take(network(ip), cost - kb, Instant::now())
    {
        return too_much_data(wait);
    }
    for (limiter, name) in [
        (&state.limits.game, "LIMIT_GAME_KB_PER_MINUTE"),
        (&state.limits.game_day, "LIMIT_GAME_MB_PER_DAY"),
    ] {
        if let Err(wait) = limiter.take(batch.game_id.clone(), cost, Instant::now()) {
            tracing::warn!(game_id = %batch.game_id, "over {name}; events refused");
            return too_much_data(wait);
        }
    }

    // A game with its own key exists already.
    if key_game.is_none() {
        let added = match state.store.game_exists(&batch.game_id).await {
            Ok(true) => Ok(()),
            Ok(false) => {
                if let Err(wait) = state.limits.new_games.take((), 1.0, Instant::now()) {
                    tracing::warn!("API_KEY added too many games in an hour; a new one is refused");
                    return too_much_data(wait);
                }
                state.store.ensure_game(&batch.game_id).await
            }
            Err(err) => Err(err),
        };
        if let Err(err) = added {
            tracing::error!(%err, game_id = %batch.game_id, "failed to register game");
            return ApiError::failed("failed to register game").into_response();
        }
    }
    match state
        .store
        .insert_events(&batch.game_id, &batch.events)
        .await
    {
        Ok(new) => state.metrics.note_events(new),
        Err(err) => {
            tracing::error!(err = %format!("{err:#}"), game_id = %batch.game_id, "failed to store events");
            return ApiError::failed("failed to store events").into_response();
        }
    }

    (
        StatusCode::OK,
        Json(Envelope {
            success: true,
            message: "ok".to_owned(),
            data: Some(json!({ "accepted": accepted })),
            error: String::new(),
        }),
    )
        .into_response()
}

/// Rolls batch-level defaults down onto each event: the batch `game_id` always
/// wins, empty string fields inherit the batch value, `None` optionals inherit
/// the batch optional, and a missing timestamp defaults to `now`.
fn roll_down(batch: &mut EventBatch, now: OffsetDateTime) {
    for event in &mut batch.events {
        event.game_id = batch.game_id.clone();
        if event.session_id.is_empty() {
            event.session_id = batch.session_id.clone();
        }
        if event.player_id.is_empty() {
            event.player_id = batch.player_id.clone();
        }
        if event.platform.is_none() {
            event.platform = batch.platform.clone();
        }
        if event.app_version.is_none() {
            event.app_version = batch.app_version.clone();
        }
        if event.os_version.is_none() {
            event.os_version = batch.os_version.clone();
        }
        if event.country.is_none() {
            event.country = batch.country.clone();
        }
        event.normalize(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_trusted_proxy_names_the_player_and_only_its_own_entry_counts() {
        let mut headers = HeaderMap::new();
        let peer: Option<IpAddr> = "10.0.0.2".parse().ok();
        let cfg = |trust_proxy, client_ip_header| LimitConfig {
            ip_kb: 0,
            game_kb: 0,
            game_mb_per_day: 0,
            trust_proxy,
            client_ip_header,
        };
        let (direct, proxy) = (cfg(false, None), cfg(true, None));
        assert_eq!(client_ip(&headers, peer, &proxy), peer);
        headers.insert("x-forwarded-for", "1.1.1.1, 203.0.113.7".parse().unwrap());
        assert_eq!(client_ip(&headers, peer, &direct), peer);
        assert_eq!(
            client_ip(&headers, peer, &proxy),
            "203.0.113.7".parse().ok()
        );
        headers.append("x-forwarded-for", "not an address".parse().unwrap());
        assert_eq!(client_ip(&headers, peer, &proxy), peer);

        let cloudflare = cfg(true, Some("CF-Connecting-IP".parse().unwrap()));
        assert_eq!(client_ip(&headers, peer, &cloudflare), peer);
        headers.insert("cf-connecting-ip", "198.51.100.9".parse().unwrap());
        assert_eq!(client_ip(&headers, peer, &proxy), peer);
        assert_eq!(
            client_ip(&headers, peer, &cloudflare),
            "198.51.100.9".parse().ok()
        );
    }

    #[test]
    fn a_time_far_ahead_becomes_the_servers_time() {
        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        for (hours_ahead, kept) in [(-10_000, true), (23, true), (25, false)] {
            let at = now + time::Duration::hours(hours_ahead);
            let mut event: Event = serde_json::from_value(json!({"event_type": "a"})).unwrap();
            event.timestamp = Some(at);
            event.normalize(now);
            assert_eq!(event.timestamp, Some(if kept { at } else { now }));
        }
    }

    #[test]
    fn roll_down_fills_empty_event_fields_from_batch() {
        let mut batch = EventBatch {
            game_id: "g1".to_owned(),
            session_id: "sess".to_owned(),
            player_id: "p1".to_owned(),
            platform: Some("ios".to_owned()),
            app_version: Some("1.2.3".to_owned()),
            os_version: Some("18".to_owned()),
            country: Some("us".to_owned()),
            events: vec![Event {
                game_id: String::new(),
                session_id: String::new(),
                player_id: String::new(),
                event_type: "level_up".to_owned(),
                seq: None,
                params: None,
                platform: None,
                app_version: None,
                os_version: None,
                country: None,
                timestamp: None,
            }],
        };

        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).expect("valid timestamp");
        roll_down(&mut batch, now);

        let event = &batch.events[0];
        assert_eq!(event.game_id, "g1");
        assert_eq!(event.session_id, "sess");
        assert_eq!(event.player_id, "p1");
        assert_eq!(event.platform.as_deref(), Some("ios"));
        assert_eq!(event.app_version.as_deref(), Some("1.2.3"));
        assert_eq!(event.os_version.as_deref(), Some("18"));
        assert_eq!(event.country.as_deref(), Some("us"));
        assert_eq!(event.timestamp, Some(now));
    }

    #[test]
    fn roll_down_keeps_existing_event_fields_and_batch_game_id_wins() {
        let stamped = OffsetDateTime::from_unix_timestamp(1_600_000_000).expect("valid timestamp");
        let mut batch = EventBatch {
            game_id: "g1".to_owned(),
            session_id: "sess".to_owned(),
            player_id: "p1".to_owned(),
            platform: None,
            app_version: None,
            os_version: None,
            country: None,
            events: vec![Event {
                game_id: "ev-own".to_owned(),
                session_id: "ev-sess".to_owned(),
                player_id: "ev-player".to_owned(),
                event_type: "xp".to_owned(),
                seq: None,
                params: None,
                platform: Some("android".to_owned()),
                app_version: Some("9.9".to_owned()),
                os_version: Some("14".to_owned()),
                country: Some("ca".to_owned()),
                timestamp: Some(stamped),
            }],
        };

        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).expect("valid timestamp");
        roll_down(&mut batch, now);

        let event = &batch.events[0];
        assert_eq!(event.game_id, "g1", "batch game_id always wins");
        assert_eq!(event.session_id, "ev-sess");
        assert_eq!(event.player_id, "ev-player");
        assert_eq!(event.platform.as_deref(), Some("android"));
        assert_eq!(event.app_version.as_deref(), Some("9.9"));
        assert_eq!(
            event.timestamp,
            Some(stamped),
            "existing timestamp preserved"
        );
    }

    #[test]
    fn roll_down_defaults_missing_timestamps() {
        let mut batch = EventBatch {
            game_id: "g1".to_owned(),
            session_id: String::new(),
            player_id: String::new(),
            platform: None,
            app_version: None,
            os_version: None,
            country: None,
            events: vec![
                Event {
                    game_id: String::new(),
                    session_id: String::new(),
                    player_id: String::new(),
                    event_type: "a".to_owned(),
                    seq: None,
                    params: None,
                    platform: None,
                    app_version: None,
                    os_version: None,
                    country: None,
                    timestamp: None,
                },
                Event {
                    game_id: String::new(),
                    session_id: String::new(),
                    player_id: String::new(),
                    event_type: "b".to_owned(),
                    seq: None,
                    params: None,
                    platform: None,
                    app_version: None,
                    os_version: None,
                    country: None,
                    timestamp: None,
                },
            ],
        };

        let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).expect("valid timestamp");
        roll_down(&mut batch, now);

        assert!(
            batch
                .events
                .iter()
                .all(|event| event.timestamp == Some(now))
        );
    }
}
