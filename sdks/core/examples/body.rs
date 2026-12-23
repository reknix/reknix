//! Prints one request body. CI posts it to a real server:
//! `cargo run --example body -- my-game | curl --json @- -H "X-Game-Key: $KEY" $URL/api/v1/events`

use std::time::{SystemTime, UNIX_EPOCH};

use reknix_core::{Client, Config, Value};

fn main() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |time| time.as_secs_f64());
    let game_id = std::env::args().nth(1).expect("usage: body <game id>");
    // A real game takes 16 random bytes from the system.
    let seed = now.to_be_bytes().repeat(2).try_into().unwrap();
    let mut client = Client::new(Config {
        platform: std::env::consts::OS,
        app_version: "1.0",
        ..Config::new(&game_id, seed)
    });
    client.set_consent(true, now);
    client.track(
        "level_end",
        &[
            ("level", Value::Int(3)),
            ("seconds", Value::Float(12.5)),
            ("won", Value::Bool(true)),
            ("name", Value::Str("Ñanay \"🩴\"\n\u{1}")),
            ("nothing", Value::Float(f64::NAN)),
        ],
        now,
    );
    client.flush(now);
    let body = client.poll(now).expect("a batch");
    println!("{}", std::str::from_utf8(body).unwrap());
}
