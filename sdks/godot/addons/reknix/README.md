# Reknix for Godot

Player analytics for Godot 4.4 and newer, sent to your own reknix server. MIT licence.
One script, no native library, nothing to compile.

1. Copy `addons/reknix` into your project and turn on **Reknix** in Project Settings > Plugins.
2. Fill in Project Settings > Reknix: server URL, game id and game key. Add your game in the reknix dashboard to get its key.
3. Ask the player, then record what you want to know:

```gdscript
Reknix.set_consent(true)
Reknix.track("level_end", {"level": 3, "won": true, "seconds": 41})
```

- **Consent first.** Nothing is recorded before `set_consent(true)`. The choice is remembered.
  `set_consent(false)` deletes the player id and unsent events on the device.
- **Private.** The player id is random. No device id, name or location is read. The server still
  sees the IP address, like any website. Say in your privacy policy that you collect this data.
- **Sessions** start and end by themselves (`session_start`, `session_end`). A session ends when the node leaves
  the tree, so `get_tree().quit()` counts and a cancelled quit does not. `session_end` goes out at the next launch.
- **Offline.** Up to 1,000 events wait on disk and go out later, in batches of 50. New events are on disk within
  5 seconds, so a crash loses little. After a game update, old events keep their old version.
- **Limits.** Event names are cut to 64 characters; `.` and `..` are ignored. A param that would take an event's params
  over 8,000 bytes is left out, with a warning. `INF` and `NAN` become `null`, as does anything nested over 16 deep.
  Control characters other than tab and line breaks are removed.
- **The game key is not a secret.** Anyone can read it from a shipped game. It can only add events to this game.
  Never put the `ADMIN_KEY` in a game.
- **Nothing counts twice.** A request without an answer is sent again. Events are numbered, so the server skips those
  it has. This needs a server newer than 0.2.0: update the server first, because an older one refuses the numbers.
