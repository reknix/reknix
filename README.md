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
- **High-throughput ingest** built on PostgreSQL `COPY`, sent in batches,
  so you can throw a lot of events at it without it falling over.
- Engine-agnostic: any client that can POST JSON can use it. The
  [Godot add-on](sdks/godot/addons/reknix) is ready; Unity, Unreal and Bevy are
  planned.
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
| `GET /api/v1/stats` | Total + active (today/7/30d) players, sessions, events, per-type and daily breakdowns |
| `GET /api/v1/games` | Registered games |
| `GET /api/v1/games/{id}/events` | Latest events for a game |
| `GET /health` `GET /metrics` | Liveness + Prometheus metrics |
| `GET /` | Embedded dashboard |

```
$ curl -X POST localhost:8080/api/v1/events \
    -H 'content-type: application/json' \
    -H "x-game-key: $API_KEY" \
    -d '{"game_id":"my-cool-game","session_id":"s-1","player_id":"p-1","events":[{"event_type":"level_start"}]}'

$ curl -H "authorization: Bearer $ADMIN_KEY" \
    'localhost:8080/api/v1/stats?game_id=my-cool-game'
```

There are two keys:

- `API_KEY` lets a game **write** events. It ships inside the game, so it is not
  a secret.
- `ADMIN_KEY` opens the dashboard's data and every endpoint that **reads** it.
  Keep it private. Without it, reading stays closed.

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
`http://your-server:8080` and sign in with `ADMIN_KEY` from `.env`.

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

# 2. Two different random keys
export API_KEY="$(openssl rand -hex 24)"     # goes into your games
export ADMIN_KEY="$(openssl rand -hex 24)"   # opens the dashboard; keep it private

# 3. API server
make dev-api                    # serves on :8080 (or cargo run --manifest-path apps/api/Cargo.toml)

# 4. Web dashboard + api client (Bun/Turborepo monorepo)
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
docs/               Architecture · decisions · monorepo plan
```

## Documentation

- **Architecture** — `docs/ARCHITECTURE.md`
- **Design decisions** — `docs/DECISIONS.md`
- **Monorepo & tooling** — `docs/MONOPLAN.md`
- **OpenAPI spec** — `packages/api-client/openapi.json`

## Status

Early but working. Ingest, stats and the Godot add-on are tested against
PostgreSQL 18 on every change. Not there yet: a key per game and
rate limits. This is the **core, open-source** project; a hosted
multi-tenant service is planned separately.

## License

**AGPL-3.0** for the server — self-hosting is free; the license protects the
service by ensuring network-visible modifications stay open. The game-engine
SDKs ship under **MIT** so they work inside Unity, Unreal, Godot and Bevy without
license friction.

Made with Rust, PostgreSQL, SvelteKit, and a whole lot of `COPY`.
