# reknix — Architecture & Contract

## Purpose

High-throughput analytics event ingestion and a stats API for game clients,
implemented in Rust as a reimplementation of the Go `sw-analytics` server
contract. Clients (Godot, Unity, Unreal, web) speak the same wire format and
receive the same JSON envelope as against the Go server.

This iteration deliberately improves the build story: the crate uses `sqlx`
0.9 with runtime query types — **no `query!` macros** — so `cargo build` never
needs a live `DATABASE_URL`. As a future hardening step, maintainers can add
offline query verification by preparing `.sqlx` metadata with
`cargo sqlx prepare` and enabling `query!`-style checking in CI.

## Module map

| Module     | Responsibility                                                                   |
| ---------- | -------------------------------------------------------------------------------- |
| `config`   | Env-driven configuration with defaults and startup validation (`Config::from_env`). |
| `error`    | `ApiError` portal plus `IntoResponse` mapping to status codes + JSON envelope.     |
| `model`    | Wire types: `Event`, `EventBatch`, `Game`, `GameStats`, `Response` (strict parsing). |
| `metrics`  | Prometheus registry and counters (events ingested, HTTP requests).               |
| `store`    | PostgreSQL access, one file per topic: `events`, `sessions`, `games`, `stats`.   |
| `insight`  | Summarizes the params of one event type (pure, no database).                     |
| `handler`  | HTTP API: router and access control, then `ingest`, `games` and `stats`.          |
| `worker`   | Retention daemon: periodic archive + prune.                                       |
| `archive`  | Archival destination behind a trait: S3-compatible (feature `s3`) or `NullArchive`. |
| `web`      | Serves the built dashboard from the binary: precompressed, cached by the browser. |
| `main`     | Process bootstrap and **DI wiring**: builds `Config` → `Store`/`Metrics`/`Archive` → `Handler` → `Router`, then serves. |

`main` owns all dependency-injection wiring; every other module is constructed
only inside `main` and passed down.

## API contract

Replicates the Go API; see the divergences below.

| Method | Path | Contract | Success | Errors |
| ------ | ---- | -------- | ------- | ------ |
| GET    | `/health` | Whether the server reaches the database. Answers within 2 seconds. | 200 `{success,data:{status}}` | 503 |
| GET    | `/metrics` | Prometheus text format. | 200 | 401 |
| GET    | `/`, `/events`, `/keys` | The dashboard. | 200 | 404 |
| POST   | `/api/v1/events` | `X-Game-Key`; at most 100 events. Stores all of them or none; `data.accepted` is their number. | 200 | 400, 401, 403, 413, 429, 500, 504 |
| GET    | `/api/v1/games` | Registered games with their write keys. | 200 | 401 |
| GET    | `/api/v1/stats?game_id=&days=` | Active, new and returning players. | 200 | 400, 401, 504 |
| GET    | `/api/v1/games/{game_id}/events?limit=` | The newest events; `limit` is 1 to 500, default 50. | 200 | 401, 504 |
| GET    | `/api/v1/games/{game_id}/event-types?days=` | Event types with their counts, most common first. | 200 | 401, 504 |
| GET    | `/api/v1/games/{game_id}/event-types/{event_type}?days=` | One event type: count per day, and what its params contain. | 200 | 401, 504 |
| POST   | `/api/v1/games/{game_id}/keys` | New write key; adds the game when it is new. | 201 | 400, 401 |
| DELETE | `/api/v1/games/{game_id}/keys/{key}` | Deletes a write key. | 200 | 401, 404 |

`days` is 1 to 365, default 30. A value outside its range counts as the default.

The dashboard's files, `/health` and `POST /api/v1/events` are open. Everything else
needs `Authorization: Bearer <ADMIN_KEY>` and answers 401 without it. The dashboard
asks for this key and keeps it for the browser tab only.

Each game has its own write keys (`games.write_keys`). The server keeps them in
memory and reads them again every 30 seconds, so a key deleted through one
instance stops working on the others within that time. The limits are also kept
in memory, so each instance counts on its own.

Limits on event data, all answered with 429 and `Retry-After`: per address and per
game each minute, and per game each day. An event counts as at least 0.5 KB, because
a short one takes room in the database too. `API_KEY` can add at most 20 new games per
hour.

An event with an empty type, a too long field, params over 8 KB, an impossible
date or a NUL character gets a 400 for the whole batch. A time more than one day
ahead is replaced by the server's time: such an event would never expire.

## Game SDKs

`sdks/core` is a Rust client without I/O, `sdks/c` the same client as a C library, and
`sdks/godot` a separate add-on in GDScript. They are MIT; the server stays AGPL.

## Data model & hot path

- One SQL statement stores a batch: its events, its `sessions` (first and last
  event, number of events), and `players` only when a player is new or plays on
  a new day. That is one trip to the database, and a failed batch stores nothing.
- Events that are sent again count once. Clients number them in their session (`seq`),
  and the session row keeps the highest number (D-007).
- `games` rows are ensured lazily via an in-memory cache: unknown IDs are
  inserted on first sight instead of rejected.
- Events more than 90 days old are stored but make no session: that device has a
  wrong clock. Events without a player and a session
  id make none either.
- The batch-level fields in `EventBatch` are rolled down onto every event in
  the handler before insert.

- The dashboard reads through its own 8 connections, so a slow page cannot stop
  games from sending. PostgreSQL ends such a query after 12 seconds.

## Retention worker

- Runs every hour, for everything older than `EVENT_RETENTION_DAYS`. One instance
  does the work (advisory lock). The first run is one hour after the start.
- With `STORAGE_ENDPOINT`, events first go to S3-compatible storage (Cloudflare R2,
  MinIO, AWS S3), up to 10,000 events or 16 MB in one file:
  `archive/YYYY/MM/DD/<time>-<first id>-<last id>-events.jsonl`, one JSON object per
  line.
- Exactly the archived events are deleted, after the upload. When the delete fails,
  the next run archives them again: use `id` to find lines that are there twice.
- Months that are over are dropped as whole partitions, with an archive only once they
  are empty.
- Without `STORAGE_ENDPOINT` old events are deleted for good. The log says at start
  which of the two happens.
- Then deletes the sessions of expired days and the players who were not seen
  since, and keeps the totals of each day in `reporting.days`. A player who
  comes back after that counts as new.

## Dashboard

SvelteKit with `adapter-static`: it builds to plain files, so there is no Node
server. Pages load their data in `+page.ts`; the game and the period are in the
address. Charts are two small components without a library.

- **Players** reads sessions and saved totals only, never raw events.
- **Events** reads raw events of one type. Params are summarized from the newest
  20,000, so the cost stays the same when a game grows.
- The address always names the game. An unknown game shows a message, never the
  numbers of another game.
- A session counts for the UTC day it started on, and at most 24 hours of it.
- "Came back after n days" means played exactly n days after the first day.
  Only days that are over count.

## Config surface

Read from environment variables in `Config::from_env`, validated at startup. An
empty value means the default. The server does not start with a value it cannot
read, such as `EVENT_RETENTION_DAYS=365d`.

| Variable               | Default                                                            | Meaning                                  |
| ---------------------- | ------------------------------------------------------------------ | ---------------------------------------- |
| `PORT`                 | `8080`                                                             | HTTP listen port                         |
| `ALLOWED_ORIGINS`      | `""` (no other website)                                            | Websites whose games may send events (CORS), with commas between them, or `*`. Only for `POST /api/v1/events` |
| `MAX_BODY_BYTES`       | `1048576` (1 MiB)                                                  | Event-posting body limit                 |
| `DATABASE_URL`         | `postgres://analytics:analytics@localhost:5432/analytics?sslmode=disable` | PostgreSQL DSN. May go through PgBouncer |
| `MIGRATION_DATABASE_URL` | *(falls back to `DATABASE_URL`)* | Direct DSN for migrations and the maintenance lock (bypasses PgBouncer) |
| `DB_MAX_OPEN_CONNS`    | `25`                                                               | Most connections for events. The dashboard has 8 more |
| `DB_MAX_IDLE_CONNS`    | `10`                                                               | Connections kept open                    |
| `DB_CONN_MAX_LIFETIME` | `30m`                                                              | Connection max lifetime                  |
| `EVENT_RETENTION_DAYS` | `90`                                                               | Days to keep events and sessions. Older ones are deleted. 0 keeps them forever |
| `STORAGE_ENDPOINT`     | `""` (empty disables archival)                                     | S3-compatible endpoint, with `https://` or `http://` |
| `STORAGE_BUCKET`       | `analytics`                                                        | Object-storage bucket                    |
| `STORAGE_ACCESS_KEY`   | `""`                                                               | Credential access key                    |
| `STORAGE_SECRET_KEY`   | `""`                                                               | Credential secret key                    |
| `STORAGE_REGION`       | `auto`                                                             | Endpoint region (see divergences)        |
| `API_KEY`              | `""` (only game keys can write)                                     | Optional key that can write to every game. Prefer a key per game |
| `ADMIN_KEY`            | `""` (empty closes all reads)                                      | Key for the dashboard, the read endpoints and the game keys. Must differ from `API_KEY` |
| `LIMIT_IP_KB_PER_MINUTE`   | `2000`                                                         | Event data accepted from one address (an IPv6 /64 counts as one). 0 is no limit |
| `LIMIT_GAME_KB_PER_MINUTE` | `20000`                                                        | Event data accepted for one game. 0 is no limit |
| `LIMIT_GAME_MB_PER_DAY`    | `5000`                                                         | Event data accepted for one game per day. 0 is no limit |
| `TRUST_PROXY`          | `false`                                                            | Take the address from the last `X-Forwarded-For` entry. Only set it behind a proxy |
| `CLIENT_IP_HEADER`     | `""`                                                               | Take the address from this header, such as `CF-Connecting-IP`. Only when every request comes through the proxy that sets it |
| `LOG_LEVEL`            | `info`                                                             | Tracing filter level                     |

## Operations

- **Graceful shutdown**: in-flight requests drain before the process exits.
- **Request IDs**: each API request has an `x-request-id`, sent by the client or made
  here. It is in the log lines of the request and in the answer.
- **gzip**: response compression where the client accepts it.
- **Timeouts**: 30s API timeout; 12s for the queries of the dashboard.
- **Panic recovery**: any handler panic is caught and returns the usual 500 answer.
- **Prometheus**: `/metrics` exposes counters; HTTP requests are labeled by
  method, matched route template and status. Invented methods share the label `other`.
- **Behind two proxies**, such as Cloudflare and Caddy, the last `X-Forwarded-For`
  entry is the first proxy, so all players would share one limit. Set
  `CLIENT_IP_HEADER`. Docker without IPv6 networking has the same effect for players
  who come over IPv6: they all appear as the Docker gateway.
- **Offline build**: `cargo build --release` needs no `DATABASE_URL` (no
  `query!` macros). Future CI SQL checks can use `cargo sqlx prepare` to emit
  offline `.sqlx` metadata.
- **Tests**: unit tests inline per module (`#[cfg(test)]` in `src/*.rs`);
  `tests/api_smoke.rs` covers serialization, parsing and metrics;
  `tests/database.rs` runs the server against a real PostgreSQL in CI.

## Divergences from Go

Each deliberate difference from the Go implementation:

- **Metrics route label** uses the matched route template (e.g.
  `/api/v1/games/{game_id}/events`) rather than the raw request path, keeping
  the label cardinality bounded.
- **`STORAGE_REGION` added**: required for AWS S3 credentials; R2/MinIO
  accept `auto`.
- **Oversize bodies → HTTP 413** (was 400 in Go).
- **No immediate prune on boot**: same as Go — the retention worker waits one
  full interval before the first prune.
- **An unreadable setting stops the start** instead of becoming the default.

## Database

### Schema layout (multi-schema)

Migrations live in `migrations/unified/` and apply in order. The schema is
split by concern:

| Schema    | Objects                                            | Migration      |
| --------- | -------------------------------------------------- | -------------- |
| `games`   | `game_registry`, `write_keys`, `game_settings` (for later) | `0002_games`, `0007_write_keys` |
| `analytics` | `events` (partitioned), `sessions`, `players`     | `0003_analytics`, `0008_sessions` |
| `reporting` | `days`: totals of days whose sessions are deleted  | `0008_sessions` |
| (partition mgmt) | `create_event_partition()` helper + monthly partitions | `0005_partitions`, `0006_partition_backfill` |

### Partitioning (`analytics.events`)

`analytics.events` is partitioned by range on `created_at` (monthly). The
`0005_partitions_init` migration creates:

1. **Monthly leaf partitions** for the current month and a rolling window of
   future months (`events_YYYY_MM`), e.g. `events_2026_09`.
2. **A DEFAULT partition** (`events_default`) as a safety net so ingestion never
   fails on an out-of-window timestamp.
3. **An idempotent helper function** `analytics.create_event_partition(date)`
   for manual or scheduled partition creation.

**Rolling window maintenance:** the maintenance worker creates the current month
and the next three at startup and then every hour. No external schedule is needed.

> **Note:** the DEFAULT partition holds any row whose month has no partition yet.
> PostgreSQL refuses to create that month while such rows exist, so
> `create_event_partition()` moves them first (`0006_partition_backfill.sql`).

Use a database for reknix alone. The first migrations create the extensions
`uuid-ossp`, `pg_stat_statements` and `pg_trgm`, which needs a superuser unless they
exist already, and use and later drop tables in a schema named `core`.

### PgBouncer

PgBouncer works in transaction pooling mode from version 1.21 with
`max_prepared_statements` above 0. Not tested in CI.

`MIGRATION_DATABASE_URL` is provided as an optional env variable (similar to
Prisma's `DIRECT_DATABASE_URL`) for DDL operations that should bypass PgBouncer
(e.g. migrations that use advisory locks or session-level features). If
unspecified, migrations run over the same DSN as the application pool.

| DSN variable            | Points to  | Used for                                       |
| ----------------------- | ---------- | ---------------------------------------------- |
| `DATABASE_URL`          | PgBouncer  | All runtime queries (reads and ingest)       |
| `MIGRATION_DATABASE_URL`| Direct PG  | Migrations and the maintenance lock (falls back to `DATABASE_URL`) |
