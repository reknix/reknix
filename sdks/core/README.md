# reknix-core

The reknix analytics client without any I/O, for Rust games (Bevy, macroquad, gdext, your own). MIT licence, no dependencies.
There is a ready engine add-on only for [Godot](../godot/addons/reknix). Other engines call this crate, or the [C library](../c), directly for now.

What your game does:

1. Create a `Client` with 16 fresh random bytes (the same bytes twice give the same player id) and `load` what you stored last time.
2. Call `set_consent(true, now)` after the player agrees. Nothing is recorded before that.
3. Call `track` when something happens, and `poll` every frame.
4. When `poll` returns a body, `POST` it to `/api/v1/events` with `X-Game-Key`, then call `response` with the status (0 if it failed).
5. Store what `save` returns, and tell the client about `pause`, `resume` and `close`.

`now` is seconds since 1970 (UTC). The server URL and game key stay in your code.

| Call | What it does |
| ---- | ------------ |
| `Client::new(Config)` | `Config::new(game_id, seed)`, then platform, versions, send interval, memory limit |
| `load(blob, now)` | Restores the last run and ends its session if it was killed |
| `set_consent(agreed, now)` | Refusing deletes the player id and unsent events |
| `track(name, params, now)` | Records an event. Does not allocate |
| `begin(name)`, `param(key, value)`, `end(now)` | The same, one param at a time |
| `poll(now)` | The JSON body to send, when a batch is due |
| `response(status, now)` | 200 drops the batch, 400, 413 and 422 drop and report it, anything else retries |
| `flush(now)` | Sends at the next `poll` |
| `pause(now)`, `resume(now)` | A break over 300 seconds starts a new session |
| `close(now)` | Ends the session. A later event starts a new one |
| `save()` | Bytes to store: at once after important changes, every 5 seconds for new events |
| `pending()` | Events not yet accepted |

```toml
[dependencies]
reknix-core = { git = "https://github.com/reknix/reknix" }
```

```rust
use reknix_core::{Client, Config, Value};

let mut reknix = Client::new(Config {
    platform: "windows",
    app_version: "1.0",
    ..Config::new("my-game", random_16_bytes())
});
reknix.load(&read_file(), now());
reknix.set_consent(true, now());
reknix.track("level_end", &[("level", Value::Int(3))], now());

// Every frame:
if let Some(body) = reknix.poll(now()) {
    start_request(body); // later: reknix.response(status, now())
}
if let Some(blob) = reknix.save() {
    write_file(blob);
}
```

Events wait in a buffer of 64 KB (`max_bytes`) and at most 1,000 of them; the oldest go first.
Params are numbers, booleans and text, not lists or objects.

Names and keys are cut to 64 characters, text values to 1,024, and a param that takes the params over 8,000 bytes is left out.
Store the bytes so that a crash cannot leave half a file: write a temporary file, then rename it over the old one.
After a game update, events of the old version keep their platform and versions.
A request without an answer is sent again. Events are numbered in their session, so the server skips those it has.
This needs a server newer than 0.2.0: update the server first, because an older one refuses the numbers.
