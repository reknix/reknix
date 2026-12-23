# reknix

**Player analytics for games. Recon your players' moves.**

reknix ingests high-volume player event streams and turns them into the
questions every game team asks: *who's coming back, where do they drop off,
what keeps them playing, and what are they actually doing?*

It's a self-hostable, single-node-first analytics server written in Rust —
fast to run, easy to deploy, and open source.

## Why reknix

Game analytics shouldn't mean handing your hardest-to-collect data — every
session, every event, every purchase — to a third party you don't control.
reknix gives you **your own** telemetry pipeline that runs on hardware you own:

- One lightweight, **static binary** (no runtime, no interpreter, no dockerizing
  a language runtime) — drop it on a box and it runs.
- **High-throughput ingest** built on PostgreSQL: one statement per batch,
  so you can throw a lot of events at it without it falling over.
- Engine-agnostic: any client that can POST JSON can use it. There is a
  [Godot add-on](sdks/godot/addons/reknix). Rust games can use the
  [core crate](sdks/core), and other engines the [C library](sdks/c); there are
  no add-ons for Unity, Unreal or Bevy yet.
- **Open source under AGPL**, so self-hosting is always free and you're never
  locked in.

## How it works

Game clients batch events and send them to the server:

```
POST /api/v1/events
```

```json
{
  "game_id": "my-cool-game",
  "session_id": "s-7f4c",
  "player_id": "p-1024",
  "platform": "android",
  "app_version": "1.3.0",
  "events": [
    { "event_type": "level_start", "params": { "level": 3 } },
    { "event_type": "level_complete", "params": { "level": 3, "time_sec": 142 } },
    { "event_type": "purchase", "params": { "sku": "starter_pack", "price_usd": 4.99 } }
  ]
}
```

Batch-level fields (like `game_id`, `platform`, `app_version`) roll down onto
every event, so your client only sends them once. Events land in PostgreSQL,
where they're aggregated for the dashboard.

Then ask your servers questions:

| Endpoint | Returns |
| -------- | ------- |
| `GET /api/v1/stats` | Active, new and returning players, play time, platforms and versions |
| `GET /api/v1/games/{id}/event-types` | Event types and how often they happened |
| `GET /api/v1/games/{id}/event-types/{type}` | One type per day, with a summary of its params |
| `GET /api/v1/games` | Registered games |
| `GET /api/v1/games/{id}/events` | Latest events for a game |
| `GET /health` `GET /metrics` | Liveness + Prometheus metrics |
| `GET /` | The dashboard |

```
$ curl -X POST localhost:8080/api/v1/events \
    -H 'content-type: application/json' \
    -H "x-game-key: $GAME_KEY" \
    -d '{"game_id":"my-cool-game","session_id":"s-1","player_id":"p-1","events":[{"event_type":"level_start"}]}'

$ curl -H "authorization: Bearer $ADMIN_KEY" \
    'localhost:8080/api/v1/stats?game_id=my-cool-game'
```

There are two kinds of keys:

- A **game key** can only **write** events, and only for its own game. It ships
  inside the game, so it is not a secret. Add your game in the dashboard to get
  one, or run
  `curl -X POST -H "authorization: Bearer $ADMIN_KEY" localhost:8080/api/v1/games/my-cool-game/keys`.
- `ADMIN_KEY` opens the dashboard's data, every endpoint that **reads** it, and
  the game keys. Keep it private. Without it, all of that stays closed.

A game can have several keys. To replace one, add a new key, release an update of
the game, and delete the old key when few players still use it.

Because anyone can take the key out of a game, the server also limits how much
data it accepts: 2,000 KB per minute from one address and 20,000 KB per minute
for one game. A batch over the limit gets a 429, and the game sends it again
later. Change them with `LIMIT_IP_KB_PER_MINUTE` and `LIMIT_GAME_KB_PER_MINUTE`
(0 is no limit).

Everything speaks a shared JSON envelope (`{success, message, data, error}`),
and the API contract is published as **OpenAPI 3.1** so the web dashboard and a
typed TypeScript client are generated from the same source of truth.

## Install

You need a server with [Docker](https://docs.docker.com/engine/install/).

```bash
git clone https://github.com/reknix/reknix && cd reknix
./install.sh
```

This creates random keys in `.env`, then starts reknix and PostgreSQL. Open
`http://your-server:8080`, sign in with `ADMIN_KEY` from `.env`, and add your
game to get its key.

With a domain that points to the server, you get HTTPS too:

```bash
DOMAIN=stats.example.com ./install.sh
```

- **Update:** `git pull && docker compose up -d --build --wait`
- **Back up:** `docker compose exec -T db pg_dump -U reknix -Fc reknix > reknix.dump`
- **Stop:** `docker compose down` (your data stays)

The first install builds reknix from source, which takes several minutes and
about 4 GB of memory.

## Develop
Requirements: a recent Rust toolchain, [Bun](https://bun.sh) for the web
workspace, and PostgreSQL 18.

```bash
# 1. Database
export DATABASE_URL='postgres://analytics:analytics@localhost:5432/analytics?sslmode=disable'

# 2. A random key
export ADMIN_KEY="$(openssl rand -hex 24)"   # opens the dashboard; keep it private

# 3. API server
make dev-api                    # serves on :8080 (or cargo run --manifest-path apps/api/Cargo.toml)

# 4. Web dashboard + api client (Bun workspace)
bun install
make dev-web                    # or: cd apps/web && bun dev
```

Configuration is env-driven with sane defaults — see `docs/` and the OpenAPI
spec for the full reference.

## Repository layout

```
apps/api/           Rust server: ingest, stats, worker, OpenAPI contract
apps/web/           SvelteKit dashboard
packages/api-client Typed TypeScript client generated from the OpenAPI spec
sdks/godot/         Godot add-on and its tests
sdks/core/          Rust client without I/O, for any engine
sdks/c/             The same client as a C library
docs/               Architecture and decisions
```

## Documentation

- **Architecture** — `docs/ARCHITECTURE.md`
- **Design decisions** — `docs/DECISIONS.md`
- **OpenAPI spec** — `packages/api-client/openapi.json`

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems [privately](SECURITY.md).

## Status

Early but working. Ingest, stats and the Godot add-on are tested against
PostgreSQL 18 on every change. This is the **core, open-source** project; a hosted
multi-tenant service is planned separately.

## License

**AGPL-3.0** for the server — self-hosting is free; the license protects the
service by ensuring network-visible modifications stay open. The game-engine
SDKs ship under **MIT** so they work inside Unity, Unreal, Godot and Bevy without
license friction.

Made with Rust, PostgreSQL, SvelteKit, and as little else as possible.
