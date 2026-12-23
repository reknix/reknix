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

- One small server with the dashboard inside. It needs only PostgreSQL.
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

When an answer gets lost, a client has to send the batch again. To count its events
only once, give each one a `seq`: 1, 2, 3 and so on inside its `session_id`. Send one
batch at a time, oldest events first: the server skips numbers that are not above the
last one it has. The SDKs do this for you.

Then ask your server:

| Endpoint | Returns |
| -------- | ------- |
| `GET /api/v1/stats` | Active, new and returning players, play time, platforms and versions |
| `GET /api/v1/games/{id}/event-types` | Event types and how often they happened |
| `GET /api/v1/games/{id}/event-types/{type}` | One type per day, with a summary of its params |
| `GET /api/v1/games` | Registered games |
| `GET /api/v1/games/{id}/events` | Latest events for a game |
| `POST /api/v1/games/{id}/keys`, `DELETE .../keys/{key}` | Adds and deletes game keys |
| `GET /health` | Is the server up? |
| `GET /metrics` | Prometheus metrics. Needs `Authorization: Bearer <ADMIN_KEY>` |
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
data it accepts: 2,000 KB per minute from one address, 20,000 KB per minute for
one game and 5,000 MB per day for one game. A batch over a limit is refused, and
the game can send it again later. See [Settings](#settings).

The API answers in one JSON shape (`{success, message, data, error}`). It is
described in **OpenAPI 3.1**, and the typed TypeScript client that the dashboard
uses is generated from that description.

## Install

You need a server with [Docker](https://docs.docker.com/engine/install/) and git.

```bash
git clone https://github.com/reknix/reknix && cd reknix
./install.sh
```

This creates random keys in `.env`, builds reknix from source and starts it with
PostgreSQL. The first build takes several minutes and about 4 GB of memory.

### Open the dashboard

Sign in with `ADMIN_KEY` from `.env`, then add your game to get its key.

- **Public server.** Point a domain at it, open ports 80 and 443, and install with
  HTTPS. Games on the internet can then send their events.

  ```bash
  DOMAIN=stats.example.com ./install.sh
  ```

- **Private look.** Without a domain, only the server itself can reach port 8080.
  On your computer, run `ssh -L 8080:localhost:8080 your-server`, then open
  `http://localhost:8080`.
- **Trusted network only.** `LISTEN=8080 ./install.sh` opens port 8080 to everyone
  who can reach the server. Nothing is encrypted, so they can read your
  `ADMIN_KEY` on the way. A `ufw` rule does not block this: Docker opens its ports
  past it.

## Settings

Add a line to `.env`, then run `docker compose up -d`.

| Setting | Default | What it does |
| ------- | ------- | ------------ |
| `LISTEN` | `127.0.0.1:8080` | Where port 8080 is open. An install without this line opens it to everyone |
| `ALLOWED_ORIGINS` | empty | Websites whose games may send events, see below |
| `EVENT_RETENTION_DAYS` | `90` | Older events are deleted. `0` keeps them forever |
| `LIMIT_IP_KB_PER_MINUTE` | `2000` | Event data from one address. `0` is no limit |
| `LIMIT_GAME_KB_PER_MINUTE` | `20000` | Event data for one game. `0` is no limit |
| `LIMIT_GAME_MB_PER_DAY` | `5000` | Event data for one game in a day. `0` is no limit |
| `MAX_BODY_BYTES` | `1048576` | The largest batch |
| `CLIENT_IP_HEADER` | empty | The header with the player's address, see below |
| `TRUST_PROXY` | `true` with a domain | Set `true` behind your own proxy |
| `DB_MAX_OPEN_CONNS` | `25` | Database connections |
| `API_KEY` | empty | One key that writes to every game. Game keys are better |
| `LOG_LEVEL` | `info` | How much the server logs |
| `STORAGE_*` | empty | The archive, see below |

`CLIENT_IP_HEADER` is for a service in front of the HTTPS server. With Cloudflare,
use `CF-Connecting-IP`. Set it only when nobody can reach your server around that
service, or players can fake their address.

### Games in a browser

A browser only lets a game send events to a server on another address when that
server allows the website. Name it, or several with commas between them:

```bash
ALLOWED_ORIGINS=https://play.example.com,https://example.com
```

Use the start of the address, without a path. `ALLOWED_ORIGINS=*` allows every website,
which some game portals need because they show the game from changing addresses. This
is about browsers only and is no protection: that is what the limits are for. Other
websites can never read your data.

### Old events

reknix deletes raw events after **90 days**, with the sessions of those days and
the players not seen since. The totals of each day stay. Change this with
`EVENT_RETENTION_DAYS`; `0` keeps everything.

To keep a copy of old events in S3-compatible storage (AWS S3, Cloudflare R2,
MinIO), add this to `.env` before they are 90 days old:

```bash
STORAGE_ENDPOINT=https://your-storage.example.com
STORAGE_ACCESS_KEY=...
STORAGE_SECRET_KEY=...
STORAGE_BUCKET=analytics   # optional
STORAGE_REGION=auto        # AWS S3 needs the real region
```

The events are stored as one JSON object per line, under `archive/`. If an upload
fails, the events stay and reknix tries again an hour later.

## Back up, update, restore

**Back up.** A failed backup leaves your last good file alone.

```bash
docker compose exec -T db pg_dump -U reknix -Fc reknix >reknix.dump.part && mv reknix.dump.part reknix.dump
```

Keep a copy of `reknix.dump` and `.env` on another machine. The dump holds player
data, and `.env` holds your keys.

**Update.** Back up first. This also updates PostgreSQL, Caddy and the images that
reknix is built from.

```bash
git pull
docker compose pull --ignore-buildable
docker compose build --pull
docker compose up -d --wait
```

**Use a published image** instead of building. Put a release number in `.env`, such
as `REKNIX_VERSION=1.2.3`. To install or update it:

```bash
git pull
docker compose pull
docker compose up -d --wait --no-build
```

**Restore.** This replaces all data with the backup. On a new server, first put your
copy of `.env` in the folder and run `./install.sh`.

```bash
docker compose stop reknix
docker compose exec -T db dropdb -U reknix --force reknix
docker compose exec -T db createdb -U reknix reknix
docker compose exec -T db pg_restore -U reknix -d reknix --single-transaction <reknix.dump
docker compose up -d --wait
```

**Stop** with `docker compose down`. Your data stays. If you lose `.env`,
`./install.sh` tells you how to get back to your data.

### Your own PostgreSQL

If you run the server without Compose, give it a PostgreSQL 18 database that
nothing else uses. Its user must be a superuser. Or a superuser creates the
extensions `uuid-ossp`, `pg_stat_statements` and `pg_trgm` in it first, and the
user may create schemas. Set `DATABASE_URL` to it.

## Develop

You need Rust 1.94 or newer, [Bun](https://bun.sh) and PostgreSQL 18.

```bash
# 1. A database. This one runs in Docker.
docker run -d -p 127.0.0.1:5432:5432 -e POSTGRES_USER=analytics \
  -e POSTGRES_PASSWORD=analytics -e POSTGRES_DB=analytics postgres:18
export DATABASE_URL='postgres://analytics:analytics@localhost:5432/analytics?sslmode=disable'

# 2. A random key, for the dashboard
export ADMIN_KEY="$(openssl rand -hex 24)"

# 3. The server, on port 8080
make dev-api

# 4. In a second terminal: the dashboard, on http://localhost:5173
bun install
make dev-web
```

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) lists every setting of the server.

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
