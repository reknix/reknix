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
- **Sessions** start and end by themselves (`session_start`, `session_end`).
- **Offline.** Up to 1,000 events wait on disk and go out later, in batches of 50.
- **The game key is not a secret.** Anyone can read it from a shipped game. It can only add events to this game.
  Never put the `ADMIN_KEY` in a game.
- A request that times out can be sent again, so an event can rarely count twice.
