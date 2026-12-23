# reknix for C

The reknix analytics client as a C library, for raylib, SDL, Unity, Unreal, GameMaker or your own engine. MIT licence.
There is a ready engine add-on only for [Godot](../godot/addons/reknix). Other engines call this library directly for now.
GameMaker extensions pass only numbers and text, so they need a small wrapper, which is not included.

```bash
cargo build --release   # in this folder; the library is in target/release
```

You get `reknix.dll`, `libreknix.so` or `libreknix.dylib`, a static library, and [`reknix.h`](reknix.h).
Every change is tested on Linux and Windows, not on macOS.
The static library also needs the system libraries that `cargo rustc --release --crate-type staticlib -- --print native-static-libs` lists.

What your game does:

1. `reknix_new` with 16 fresh random bytes (NULL or all zero gives no client), then `reknix_load` with what you stored last time.
2. `reknix_set_consent(client, 1, now)` after the player agrees. Nothing is recorded before that.
3. Record events when something happens, and call `reknix_poll` every frame.
4. When it returns a body, `POST` it to `/api/v1/events` with `X-Game-Key`, then call `reknix_response` with the status (0 if it failed).
5. Store what `reknix_save` returns, and call `reknix_pause`, `reknix_resume` and `reknix_close`.

| Call | What it does |
| ---- | ------------ |
| `reknix_new`, `reknix_free` | Creates and destroys a client |
| `reknix_load` | Restores the last run |
| `reknix_set_consent`, `reknix_has_consent` | The player's choice |
| `reknix_track` | An event without params |
| `reknix_begin`, `reknix_param_int` / `_float` / `_bool` / `_str`, `reknix_end` | An event with params |
| `reknix_poll` | The JSON body to send, when a batch is due |
| `reknix_response` | The HTTP status of that body |
| `reknix_flush` | Sends at the next poll |
| `reknix_pause`, `reknix_resume`, `reknix_close` | App life cycle |
| `reknix_save` | Bytes to store: at once after important changes, every 5 seconds for new events |
| `reknix_pending` | Events not yet accepted |

```c
reknix_client *r = reknix_new("my-game", "windows", "1.0", "", 30, 0, seed);
reknix_load(r, blob, blob_len, now);
reknix_set_consent(r, 1, now);

reknix_begin(r, "level_end");
reknix_param_int(r, "level", 3);
reknix_end(r, now);

/* every frame */
size_t len;
const char *body = reknix_poll(r, now, &len);
if (body) start_request(body, len); /* later: reknix_response(r, status, now) */
```

The whole loop, with safe storage and a place for your HTTP client, is in [examples/minimal.c](examples/minimal.c).
Names and keys are cut to 64 characters, text values to 1,024, and a param that takes the params over 8,000 bytes is left out.
A request without an answer is sent again. Events are numbered in their session, so the server skips those it has.
This needs a server newer than 0.2.0: update the server first, because an older one refuses the numbers.
