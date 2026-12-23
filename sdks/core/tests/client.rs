//! The cases of the Godot add-on's test, then random input.

use reknix_core::{Client, Config, Outcome, Value, BATCH, MAX_QUEUE};
use serde_json::Value as Json;

const T: f64 = 1_790_000_000.0;

fn config() -> Config<'static> {
    Config {
        platform: "linux",
        app_version: "1.0",
        os_version: "6",
        ..Config::new("test-game", *b"0123456789abcdef")
    }
}

fn client() -> Client {
    Client::new(config())
}

fn agreed() -> Client {
    let mut c = client();
    c.set_consent(true, T);
    c
}

/// Another launch: a new seed, and the stored bytes.
fn restart(blob: &[u8], now: f64) -> Client {
    let mut c = Client::new(Config {
        seed: [7; 16],
        ..config()
    });
    c.load(blob, now);
    c
}

/// Parses a body and checks every limit of the server.
fn check(body: &[u8]) -> Json {
    assert!(body.len() <= 1 << 20, "body size");
    let json: Json = serde_json::from_slice(body).expect("valid JSON");
    let fits = |value: &Json, max: usize| {
        let text = value.as_str().expect("a string");
        assert!(
            text.chars().count() <= max && !text.contains('\0'),
            "{text}"
        );
    };
    fits(&json["game_id"], 64);
    fits(&json["player_id"], 128);
    fits(&json["platform"], 32);
    fits(&json["app_version"], 32);
    fits(&json["os_version"], 64);
    let events = json["events"].as_array().expect("events");
    assert!(!events.is_empty() && events.len() <= 100);
    for event in events {
        fits(&event["event_type"], 64);
        fits(&event["session_id"], 128);
        assert!(!["", ".", ".."].contains(&event["event_type"].as_str().unwrap()));
        let at = event["timestamp"].as_str().unwrap();
        assert!(at.len() == 20 && at.ends_with('Z'), "{at}");
        if let Some(params) = event.get("params") {
            assert!(params.is_object());
            assert!(serde_json::to_vec(params).unwrap().len() <= 8 * 1024);
        }
    }
    json
}

fn poll(c: &mut Client, now: f64) -> Option<Json> {
    c.poll(now).map(check)
}

fn types(body: &Json) -> Vec<&str> {
    let events = body["events"].as_array().unwrap();
    events
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect()
}

/// Sends everything, one accepted batch after another.
fn drain(c: &mut Client, now: f64) -> Vec<Json> {
    let mut events = Vec::new();
    while c.pending() > 0 {
        c.flush(now);
        let body = poll(c, now).expect("a batch");
        events.extend(body["events"].as_array().unwrap().clone());
        c.response(200, now);
    }
    events
}

#[test]
fn nothing_is_recorded_without_consent() {
    let mut c = client();
    c.load(&[], T);
    c.track("a", &[], T);
    c.flush(T);
    c.pause(T);
    c.resume(T + 1000.0);
    c.close(T + 1000.0);
    assert_eq!(c.pending(), 0);
    assert!(c.poll(T + 2000.0).is_none());
    assert!(c.save().is_none(), "nothing is stored");
    c.set_consent(false, T);
    assert!(c.save().is_none());
}

#[test]
fn batches_arrive() {
    let mut c = agreed();
    c.track(
        "level_end",
        &[("level", Value::Int(3)), ("won", Value::Bool(true))],
        T + 1.0,
    );
    c.flush(T + 1.0);
    let body = poll(&mut c, T + 1.0).unwrap();
    assert_eq!(body["game_id"], "test-game");
    assert_eq!(body["player_id"].as_str().unwrap().len(), 32);
    assert_eq!(types(&body), ["session_start", "level_end"]);
    let event = &body["events"][1];
    assert_eq!(event["params"]["level"], 3);
    assert_eq!(event["params"]["won"], true);
    assert_eq!(event["timestamp"], "2026-09-21T14:13:21Z");
    assert_eq!(event["session_id"], body["events"][0]["session_id"]);
    assert!(c.poll(T + 100.0).is_none(), "one batch at a time");
    assert_eq!(c.response(200, T + 2.0), Outcome::Sent(2));
    assert_eq!(c.response(200, T + 2.0), Outcome::Ignored);
    assert_eq!(c.pending(), 0);

    for _ in 0..BATCH {
        c.track("many", &[], T + 3.0);
    }
    let body = poll(&mut c, T + 3.0).expect("a full batch is due at once");
    assert_eq!(types(&body).len(), BATCH);
}

#[test]
fn a_part_batch_waits_for_the_interval() {
    let mut c = agreed();
    assert!(c.poll(T + 29.0).is_none());
    assert!(c.poll(T + 30.0).is_some());
}

#[test]
fn a_clock_set_back_does_not_stop_sending() {
    let mut c = agreed();
    assert!(c.poll(T - 86_400.0).is_some());
}

#[test]
fn failures_are_retried_and_survive_a_restart() {
    let mut c = agreed();
    c.track("kept", &[], T);
    let count = c.pending();
    c.flush(T);
    let first = c.poll(T).unwrap().to_vec();
    let Outcome::Retry(wait) = c.response(500, T) else {
        panic!("a retry");
    };
    assert_eq!(c.pending(), count, "events stay after a server error");
    assert!((3.75..=6.25).contains(&wait));
    assert!(c.poll(T + wait - 0.1).is_none(), "the retry waits");
    assert_eq!(c.poll(T + wait).unwrap(), first, "and is the same batch");
    c.response(0, T + 10.0);

    let blob = c.save().unwrap().to_vec();
    assert!(c.save().is_none(), "nothing new to store");
    let mut again = restart(&blob, T + 100.0);
    assert_eq!(
        again.pending(),
        count + 2,
        "unsent events survive a restart"
    );
    again.flush(T + 100.0);
    let body = poll(&mut again, T + 100.0).unwrap();
    assert_eq!(
        types(&body),
        ["session_start", "kept", "session_end", "session_start"]
    );
    let events = &body["events"];
    assert_eq!(events[2]["session_id"], events[1]["session_id"]);
    assert_ne!(events[3]["session_id"], events[1]["session_id"]);
    assert_eq!(events[2]["params"]["seconds"], 10);
    let old: Json = serde_json::from_slice(&first).unwrap();
    assert_eq!(
        body["player_id"], old["player_id"],
        "the player id survives"
    );
    assert_eq!(again.response(200, T + 101.0), Outcome::Sent(count + 2));
}

#[test]
fn the_wait_doubles_up_to_ten_minutes() {
    let mut c = agreed();
    let mut now = T;
    for base in [
        5.0, 10.0, 20.0, 40.0, 80.0, 160.0, 320.0, 600.0, 600.0, 600.0,
    ] {
        c.flush(now);
        assert!(c.poll(now).is_some());
        let Outcome::Retry(wait) = c.response(503, now) else {
            panic!("a retry");
        };
        assert!(wait >= base * 0.75 && wait <= base * 1.25, "{wait} {base}");
        now += wait;
    }
}

#[test]
fn other_answers_are_retried() {
    for status in [0, 201, 401, 403, 404, 429, 500, 502] {
        let mut c = agreed();
        c.flush(T);
        c.poll(T).unwrap();
        assert!(matches!(c.response(status, T), Outcome::Retry(_)));
        assert_eq!(c.pending(), 1);
    }
}

#[test]
fn refused_events_do_not_block() {
    for status in [400, 413, 422] {
        let mut c = agreed();
        c.flush(T);
        c.poll(T).unwrap();
        assert_eq!(c.response(status, T), Outcome::Refused(1));
        assert_eq!(c.pending(), 0);
    }
}

#[test]
fn the_queue_is_bounded() {
    let mut c = Client::new(Config {
        game_id: "g",
        max_bytes: 512 * 1024,
        ..config()
    });
    c.set_consent(true, T);
    for i in 0..MAX_QUEUE + 20 {
        c.track("n", &[("i", Value::Int(i as i64))], T);
    }
    assert_eq!(c.pending(), MAX_QUEUE);
    let events = drain(&mut c, T);
    assert_eq!(events.last().unwrap()["params"]["i"], MAX_QUEUE + 19);
    assert_eq!(events[0]["params"]["i"], 20);
}

#[test]
fn the_batch_in_flight_stays_when_the_queue_is_full() {
    let mut c = agreed();
    c.flush(T);
    let first = c.poll(T).unwrap().to_vec();
    for i in 0..3000 {
        c.track("n", &[("i", Value::Int(i))], T);
    }
    assert!(c.pending() <= MAX_QUEUE);
    c.response(500, T);
    c.flush(T);
    assert_eq!(c.poll(T).unwrap(), first);
    assert_eq!(c.response(200, T), Outcome::Sent(1));
    let events = drain(&mut c, T);
    assert_eq!(events.last().unwrap()["params"]["i"], 2999);
}

#[test]
fn the_byte_limit_drops_the_oldest() {
    let mut c = Client::new(Config {
        max_bytes: 2000,
        ..config()
    });
    c.set_consent(true, T);
    for i in 0..500 {
        c.track("n", &[("i", Value::Int(i))], T);
    }
    let pending = c.pending();
    assert!((10..25).contains(&pending), "{pending}");
    let events = drain(&mut c, T);
    assert_eq!(events.last().unwrap()["params"]["i"], 499);
    assert_eq!(events[0]["params"]["i"], 500 - pending as i64);
}

#[test]
fn breaks_and_sessions() {
    let mut c = agreed();
    c.pause(T + 10.0);
    c.resume(T + 310.0);
    assert_eq!(c.pending(), 1, "a short break keeps the session");
    c.pause(T + 400.0);
    c.resume(T + 701.0);
    let events = drain(&mut c, T + 701.0);
    assert_eq!(events[1]["event_type"], "session_end");
    assert_eq!(events[1]["session_id"], events[0]["session_id"]);
    assert_eq!(events[1]["params"]["seconds"], 400);
    assert_eq!(events[1]["timestamp"], "2026-09-21T14:20:00Z");
    assert_ne!(events[2]["session_id"], events[0]["session_id"]);
}

#[test]
fn closing_ends_the_session_once() {
    let mut c = agreed();
    c.close(T + 5.0);
    c.close(T + 6.0);
    let blob = c.save().unwrap().to_vec();
    assert_eq!(c.pending(), 2);
    let again = restart(&blob, T + 9.0);
    assert_eq!(again.pending(), 3, "no second session_end");
}

#[test]
fn a_paused_app_that_is_killed_ends_at_the_pause() {
    let mut c = agreed();
    c.pause(T + 20.0);
    let _ = c.poll(T + 50.0);
    let blob = c.save().unwrap().to_vec();
    let mut again = restart(&blob, T + 999.0);
    let events = drain(&mut again, T + 999.0);
    assert_eq!(events[1]["params"]["seconds"], 20);
}

#[test]
fn refusing_consent_deletes_data() {
    let mut c = agreed();
    c.track("secret", &[], T);
    c.flush(T);
    c.poll(T).unwrap();
    c.set_consent(false, T);
    assert_eq!(c.pending(), 0);
    assert_eq!(c.response(200, T), Outcome::Ignored);
    let blob = c.save().unwrap().to_vec();
    assert!(!blob.windows(6).any(|w| w == b"secret"));
    assert_eq!(&blob[6..22], [0; 16], "no player id");
    let again = restart(&blob, T);
    assert!(!again.has_consent() && again.pending() == 0);
}

#[test]
fn a_late_answer_does_not_touch_new_events() {
    let mut c = agreed();
    c.flush(T);
    let running = c.poll(T).unwrap();
    let (at, sent) = (running.as_ptr(), running.to_vec());
    c.set_consent(false, T);
    assert_eq!(c.pending(), 0);
    c.set_consent(true, T);
    c.track("new", &[], T);
    c.flush(T);
    assert!(c.poll(T + 100.0).is_none(), "the old request still runs");
    assert_eq!(c.body_with_nul().as_ptr(), at);
    assert_eq!(&c.body_with_nul()[..sent.len()], sent, "its bytes stay");
    assert_eq!(c.response(400, T + 101.0), Outcome::Ignored);
    assert_eq!(c.pending(), 2);
    let body = poll(&mut c, T + 200.0).expect("new events go out");
    assert_eq!(types(&body), ["session_start", "new"]);
}

#[test]
fn text_is_escaped_and_cut_on_a_character() {
    let long = "Ñ🩴".repeat(2000);
    let odd = "a\"b\\c\nd\re\tf\u{1}g\0h";
    let mut c = Client::new(Config {
        game_id: &long,
        platform: &long,
        app_version: odd,
        os_version: &long,
        ..config()
    });
    c.set_consent(true, T);
    c.track(
        &long,
        &[
            (odd, Value::Str(odd)),
            ("long", Value::Str(&long)),
            (&long, Value::Float(f64::NAN)),
            ("inf", Value::Float(f64::INFINITY)),
            ("big", Value::Float(1e300)),
            ("small", Value::Float(-2.5e-300)),
            ("min", Value::Int(i64::MIN)),
        ],
        T,
    );
    c.track("", &[], T);
    c.track(".", &[], T);
    c.track("..", &[], T);
    c.track("\0.", &[], T);
    let events = drain(&mut c, T);
    assert_eq!(events.len(), 2, "names the server refuses are ignored");
    let params = &events[1]["params"];
    let clean = odd.replace('\0', "");
    assert_eq!(params[&clean], clean.as_str());
    assert_eq!(params["long"].as_str().unwrap().chars().count(), 1024);
    assert_eq!(params["inf"], Json::Null);
    assert_eq!(params["big"], 1e300);
    assert_eq!(params["small"], -2.5e-300);
    assert_eq!(params["min"], i64::MIN);
    assert_eq!(events[1]["event_type"].as_str().unwrap(), &long[..32 * 6]);
}

#[test]
fn params_over_the_server_limit_are_left_out() {
    let text = "\u{1}".repeat(1024);
    let mut c = agreed();
    let keys: Vec<String> = (0..20).map(|i| format!("k{i}")).collect();
    let mut params: Vec<(&str, Value)> = keys
        .iter()
        .map(|k| (k.as_str(), Value::Str(&text)))
        .collect();
    params.push(("last", Value::Int(1)));
    c.track("big", &params, T);
    let events = drain(&mut c, T);
    assert_eq!(events[1]["params"]["last"], 1);
    assert!(events[1]["params"].as_object().unwrap().len() < 20);
}

#[test]
fn dates() {
    for (unix, text) in [
        (0.0, "1970-01-01T00:00:00Z"),
        (951_827_696.0, "2000-02-29T12:34:56Z"),
        (1_767_225_599.9, "2025-12-31T23:59:59Z"),
        (4_107_542_400.0, "2100-03-01T00:00:00Z"),
        (1e20, "9999-12-31T23:59:59Z"),
    ] {
        let mut c = client();
        c.set_consent(true, unix);
        c.flush(unix);
        assert_eq!(poll(&mut c, unix).unwrap()["events"][0]["timestamp"], text);
    }
}

#[test]
fn new_events_are_stored_every_five_seconds() {
    let mut c = agreed();
    assert!(c.save().is_some(), "consent is stored at once");
    c.track("a", &[], T + 1.0);
    assert!(c.save().is_none(), "too soon");
    let _ = c.poll(T + 4.9);
    assert!(c.save().is_none());
    let _ = c.poll(T + 5.0);
    let blob = c.save().expect("five seconds later").to_vec();
    assert_eq!(restart(&blob, T + 9.0).pending(), 4, "with the new event");
    let _ = c.poll(T + 20.0);
    assert!(c.save().is_none(), "nothing new, however long it takes");

    c.track("b", &[], T - 100.0);
    assert!(c.save().is_some(), "a clock set back does not stop saving");
    c.pause(T - 99.0);
    assert!(c.save().is_some(), "a pause is stored at once");
    c.close(T - 98.0);
    assert!(c.save().is_some(), "and so is a close");
}

#[test]
fn events_after_a_close_get_a_new_session() {
    // With the slice, and one param at a time without a time.
    for one_at_a_time in [false, true] {
        let mut c = agreed();
        c.close(T + 5.0);
        if one_at_a_time {
            // Only to tell the client the time.
            c.flush(T + 8.0);
            c.begin("still_playing");
            c.param("level", Value::Int(2));
            c.end(T + 8.0);
        } else {
            c.track("still_playing", &[("level", Value::Int(2))], T + 8.0);
        }
        let events = drain(&mut c, T + 8.0);
        let names: Vec<&str> = events
            .iter()
            .map(|e| e["event_type"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "session_start",
                "session_end",
                "session_start",
                "still_playing"
            ]
        );
        assert_eq!(events[3]["session_id"], events[2]["session_id"]);
        assert_ne!(events[2]["session_id"], events[0]["session_id"]);
        assert_eq!(events[2]["timestamp"], events[3]["timestamp"]);
        assert_eq!(events[3]["params"]["level"], 2);
    }

    let mut c = agreed();
    c.close(T);
    c.track("..", &[], T);
    c.track("session_end", &[], T);
    assert_eq!(c.pending(), 3, "no session for these");
    c.track("session_start", &[], T);
    assert_eq!(c.pending(), 5, "one new session, not one after another");
}

#[test]
fn restored_events_keep_their_platform_and_versions() {
    let mut c = agreed();
    c.track(
        "old",
        &[("app_version", Value::Str("\"timestamp\":\""))],
        T + 1.0,
    );
    c.flush(T + 1.0);
    c.poll(T + 1.0).unwrap();
    let first = c.save().unwrap().to_vec();

    let update = |blob: &[u8], app_version: &'static str| {
        let mut c = Client::new(Config {
            app_version,
            seed: [app_version.len() as u8; 16],
            ..config()
        });
        c.load(blob, T + 100.0);
        c
    };
    let mut second = update(&first, "1.1");
    let second = second.save().unwrap().to_vec();
    // A second update before anything was sent.
    let mut third = update(&second, "1.22");
    let events = drain(&mut third, T + 100.0);
    let versions: Vec<Option<&str>> = events.iter().map(|e| e["app_version"].as_str()).collect();
    // session_start, old and session_end of the first run, then the second run
    // and its end, then this run.
    assert_eq!(
        versions,
        [
            Some("1.0"),
            Some("1.0"),
            Some("1.0"),
            Some("1.1"),
            Some("1.1"),
            None
        ]
    );
    assert_eq!(events[1]["platform"], "linux");
    assert_eq!(events[1]["os_version"], "6");

    let mut same = update(&first, "1.0");
    assert!(
        drain(&mut same, T + 100.0)
            .iter()
            .all(|e| e.get("app_version").is_none()),
        "nothing is added without an update"
    );
}

fn numbers(events: &[Json]) -> Vec<Option<i64>> {
    events.iter().map(|e| e["seq"].as_i64()).collect()
}

#[test]
fn events_are_numbered_in_their_session() {
    let mut c = agreed();
    c.track("a", &[("seq", Value::Int(9))], T);
    c.flush(T);
    let first = poll(&mut c, T).unwrap();
    c.response(0, T);
    // Stored here, then one more event that never reaches the disk.
    let blob = c.save().unwrap().to_vec();
    c.track("lost", &[], T);
    c.close(T + 1.0);
    c.track("next", &[], T + 1.0);
    let events = drain(&mut c, T + 1.0);
    assert_eq!(events[..2], first["events"].as_array().unwrap()[..]);
    assert_eq!(numbers(&events), [1, 2, 3, 4, 1, 2].map(Some));

    let again = drain(&mut restart(&blob, T + 9.0), T + 9.0);
    assert_eq!(again[..2], events[..2], "the same numbers after a restart");
    let end = again[2]["seq"].as_i64().unwrap();
    assert_eq!(again[2]["event_type"], "session_end");
    assert!(end > 4, "no number that a lost event may have had");
    assert_eq!(again[3]["seq"], 1);
}

#[test]
fn numbers_leave_a_gap_where_events_were_dropped() {
    let mut c = agreed();
    for _ in 0..MAX_QUEUE + 20 {
        c.track("n", &[], T);
    }
    let numbers = numbers(&drain(&mut c, T));
    let last = MAX_QUEUE as i64 + 21;
    assert_eq!(numbers.last().unwrap(), &Some(last));
    assert!(numbers.is_sorted_by(|a, b| a < b), "always rising");
    assert_eq!(numbers.len() as i64, last - numbers[0].unwrap() + 1);
}

#[test]
fn state_saved_by_version_2_is_read() {
    let mut c = agreed();
    c.track("old", &[], T);
    let new = c.save().unwrap();
    // Without the number and the checksum.
    let mut blob = [&new[..54], &new[58..new.len() - 4]].concat();
    blob[4] = 2;
    let sum = blob.iter().fold(0x811c_9dc5u32, |sum, &b| {
        (sum ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    blob.extend_from_slice(&sum.to_le_bytes());
    let events = drain(&mut restart(&blob, T + 9.0), T + 9.0);
    let names: Vec<_> = events.iter().map(|e| &e["event_type"]).collect();
    assert_eq!(
        names,
        ["session_start", "old", "session_end", "session_start"]
    );
}

#[test]
fn state_saved_by_version_1_is_read() {
    let mut blob = b"RKNX\x01\x03".to_vec();
    blob.extend_from_slice(&[5; 16]);
    blob.extend_from_slice(&[0; 32]);
    let event = br#"{"event_type":"old","session_id":"s","timestamp":"2026-01-01T00:00:00Z"}"#;
    blob.extend_from_slice(&(event.len() as u32).to_le_bytes());
    blob.extend_from_slice(event);
    let sum = blob.iter().fold(0x811c_9dc5u32, |sum, &b| {
        (sum ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    blob.extend_from_slice(&sum.to_le_bytes());

    let mut c = restart(&blob, T);
    let events = drain(&mut c, T);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["event_type"], "old");
    assert!(events[0].get("app_version").is_none());
}

/// xorshift64*, enough to make test input.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) % n
    }

    fn text(&mut self) -> String {
        const SOME: [char; 10] = ['a', 'z', '"', '\\', '\0', '\n', '\u{7}', 'é', '中', '🩴'];
        let long = if self.below(20) == 0 { 1500 } else { 12 };
        (0..self.below(long))
            .map(|_| SOME[self.below(10) as usize])
            .collect()
    }
}

#[test]
fn random_blobs_never_panic() {
    let mut r = Random(1);
    let mut c = agreed();
    for i in 0..100 {
        c.track("n", &[("i", Value::Int(i))], T);
    }
    c.flush(T);
    c.poll(T).unwrap();
    c.response(500, T);
    let good = c.save().unwrap().to_vec();
    assert!(restart(&good, T).pending() > 100);

    for cut in 0..good.len() {
        let again = restart(&good[..cut], T);
        assert!(!again.has_consent(), "a cut blob is ignored");
    }
    for _ in 0..3000 {
        let mut bad = good.clone();
        let at = r.below(bad.len() as u64) as usize;
        bad[at] ^= 1 + r.below(255) as u8;
        assert!(!restart(&bad, T).has_consent(), "a damaged blob is ignored");

        let mut noise: Vec<u8> = (0..r.below(200)).map(|_| r.below(256) as u8).collect();
        restart(&noise, T);
        // With our header and a right checksum, the lengths are still random.
        noise.splice(0..0, [b'R', b'K', b'N', b'X', 1 + r.below(3) as u8, 7]);
        let sum = noise.iter().fold(0x811c_9dc5u32, |sum, &b| {
            (sum ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        noise.extend_from_slice(&sum.to_le_bytes());
        let mut c = restart(&noise, T);
        c.flush(T);
        let _ = c.poll(T);
        let _ = c.save();
    }
}

#[test]
fn random_use_keeps_every_limit() {
    let mut r = Random(2);
    for round in 0..150 {
        let id = r.text();
        let settings = Config {
            game_id: if round % 3 == 0 { "g" } else { &id },
            platform: &id,
            max_bytes: [1024, 4096, 65536, 1 << 20][r.below(4) as usize],
            ..config()
        };
        let mut c = Client::new(settings);
        let mut now = T;
        c.set_consent(true, now);
        for _ in 0..600 {
            now += r.below(20) as f64;
            match r.below(12) {
                0..=4 => {
                    let texts: Vec<String> = (0..r.below(12)).map(|_| r.text()).collect();
                    let params: Vec<(&str, Value)> = texts
                        .iter()
                        .map(|t| {
                            let value = match r.below(4) {
                                0 => Value::Int(r.below(1000) as i64),
                                1 => Value::Float(f64::from_bits(r.below(u64::MAX))),
                                2 => Value::Bool(r.below(2) == 0),
                                _ => Value::Str(t),
                            };
                            (t.as_str(), value)
                        })
                        .collect();
                    c.track(&r.text(), &params, now);
                }
                5 => c.flush(now),
                6 => {
                    let _ = poll(&mut c, now);
                }
                7 => {
                    let status = [0, 200, 200, 400, 500][r.below(5) as usize];
                    c.response(status, now);
                }
                8 => c.pause(now),
                9 => c.resume(now + 400.0 * r.below(2) as f64),
                10 => {
                    if let Some(blob) = c.save().map(<[u8]>::to_vec) {
                        if r.below(10) == 0 {
                            c = Client::new(settings);
                            c.load(&blob, now);
                        }
                    }
                }
                _ => {
                    if r.below(20) == 0 {
                        c.set_consent(r.below(2) == 0, now);
                    } else {
                        c.close(now);
                    }
                }
            }
            assert!(c.pending() <= MAX_QUEUE);
        }
    }
}
