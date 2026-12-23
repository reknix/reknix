# SW Analytics RS — Architecture & Contract

## Purpose

High-throughput analytics event ingestion and a stats API for game clients,
implemented in Rust as a 1:1 reimplementation of the Go `sw-analytics` server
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

Replicates the Go API exactly.

| Method | Path                                 | Contract                                                                                                             | Success                     | Errors          |
| ------ | ------------------------------------ | -------------------------------------------------------------------------------------------------------------------- | --------------------------- | --------------- |
| GET    | `/health`                            | Liveness probe; `data.status` reflects DB connectivity.                                                              | 200 `{success,data:{status}}` | 503             |
| GET    | `/metrics`                           | Prometheus text exposition format.                                                                                   | 200                         | —               |
| GET    | `/`, `/events`, `/keys`              | The dashboard.                                                                                                       | 200                         | 404             |
| POST   | `/api/v1/events`                     | `X-Game-Key` auth; max 100 events per batch; body limit; roll-down + COPY insert → `{success:true,message:"ok",data:{accepted:N}}`. | 200                  | 400/401/413/500 |
| GET    | `/api/v1/games`                      | List registered games.                                                                                               | 200                         | —               |
| GET    | `/api/v1/stats?game_id=&days=`       | Active, new and returning players; `days` defaults to 30 (1..365).                                                        | 200                         | 400             |
| GET    | `/api/v1/games/{game_id}/events?limit=` | Recent events for a game; `limit` defaults to 50, valid range 1..500.                                              | 200                         | 400             |

| GET    | `/api/v1/games/{game_id}/event-types?days=` | Event types with their counts, most common first.                                                            | 200                         | 401             |
| GET    | `/api/v1/games/{game_id}/event-types/{event_type}?days=` | One event type: count per day, and what its params contain.                                     | 200                         | 401             |
| POST   | `/api/v1/games/{game_id}/keys`       | New write key; adds the game when it is new.                                                                         | 201                         | 400/401         |
| DELETE | `/api/v1/games/{game_id}/keys/{key}` | Deletes a write key.                                                                                                 | 200                         | 401/404         |

Everything except `/events`, `/health` and `/metrics` needs
`Authorization: Bearer <ADMIN_KEY>` and answer 401 without it. The dashboard asks
for this key and keeps it for the browser tab only.

Each game has its own write keys (`games.write_keys`). The server keeps them in
memory and reads them again every 30 seconds, so a key deleted through one
instance stops working on the others within that time. The limits are also kept
in memory, so each instance counts on its own.

An event with an empty type, a too long field, params over 8 KB, an impossible
date or a NUL character gets a 400 for the whole batch.

## Game SDKs

`sdks/godot` holds the Godot add-on (MIT) with its tests. The server stays AGPL.
## Data model & hot path

- Ingestion writes through the PostgreSQL **COPY protocol** into the `events`
  table's 10-column layout (`game_id, session_id, player_id, event_type,
  params, platform, app_version, os_version, country, created_at`), with
  proper COPY text escaping (backslash, tab, newline).
- `games` rows are ensured lazily via an in-memory cache: unknown IDs are
  inserted on first sight instead of rejected.
- The same transaction updates `sessions` (first and last event, number of
  events) with one statement per batch, and `players` only when a player is new
  or plays on a new day. A failed batch stores nothing.
- Events more than 90 days old or one day in the future are stored but make no
  session: that device has a wrong clock. Events without a player and a session
  id make none either.
- The batch-level fields in `EventBatch` are rolled down onto every event in
  the handler before insert.

## Retention worker

- Runs on an interval (default **1h**), processing events in batches of
  **10k**.
- Archives to S3-compatible object storage (Cloudflare R2, MinIO, AWS S3)
  under `archive/YYYY/MM/DD/<unix>-events.jsonl` (newline-delimited JSON).
  Compiled only behind the default `s3` feature (`aws-sdk-s3`, rustls).
- Prunes expired events, then deletes rows **before `min(cutoff,
  lastArchived)`** so nothing is dropped before it is safely archived.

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
- A session counts for the UTC day it started on, and at most 24 hours of it.
- "Came back after n days" means played exactly n days after the first day.
  Only days that are over count.

## Config surface

Read from environment variables in `Config::from_env`, validated at startup.

| Variable               | Default                                                            | Meaning                                  |
| ---------------------- | ------------------------------------------------------------------ | ---------------------------------------- |
| `PORT`                 | `8080`                                                             | HTTP listen port                         |
| `MAX_BODY_BYTES`       | `1048576` (1 MiB)                                                  | Event-posting body limit                 |
| `READ_TIMEOUT`         | `5s`                                                               | Read timeout (accepted, not enforced)    |
| `WRITE_TIMEOUT`        | `15s`                                                              | Write timeout (accepted, not enforced)   |
| `IDLE_TIMEOUT`         | `60s`                                                              | Idle timeout (accepted, not enforced)    |
| `DATABASE_URL`         | `postgres://analytics:analytics@localhost:5432/analytics?sslmode=disable` | PostgreSQL DSN (routed through PgBouncer) |
| `MIGRATION_DATABASE_URL` | *(falls back to `DATABASE_URL`)* | Direct PG DSN for migrations (bypasses PgBouncer) |
| `DB_MAX_OPEN_CONNS`    | `25`                                                               | Max open connections                     |
| `DB_MAX_IDLE_CONNS`    | `10`                                                               | Max idle connections                     |
| `DB_CONN_MAX_LIFETIME` | `30m`                                                              | Connection max lifetime                  |
| `EVENT_RETENTION_DAYS` | `90`                                                               | Retention window (days)                  |
| `STORAGE_ENDPOINT`     | `""` (empty disables archival)                                     | S3-compatible endpoint URL               |
| `STORAGE_BUCKET`       | `analytics`                                                        | Object-storage bucket                    |
| `STORAGE_ACCESS_KEY`   | `""`                                                               | Credential access key                    |
| `STORAGE_SECRET_KEY`   | `""`                                                               | Credential secret key                    |
| `STORAGE_REGION`       | `auto`                                                             | Endpoint region (see divergences)        |
| `STORAGE_USE_SSL`      | `true`                                                             | Use `https` URLs                         |
| `API_KEY`              | `""` (only game keys can write)                                     | Optional key that can write to every game. Prefer a key per game |
| `ADMIN_KEY`            | `""` (empty closes all reads)                                      | Key for the dashboard, the read endpoints and the game keys. Must differ from `API_KEY` |
| `LIMIT_IP_KB_PER_MINUTE`   | `2000`                                                         | Event data accepted from one address (an IPv6 /64 counts as one). 0 is no limit |
| `LIMIT_GAME_KB_PER_MINUTE` | `20000`                                                        | Event data accepted for one game. 0 is no limit |
| `TRUST_PROXY`          | `false`                                                            | Take the address from the last `X-Forwarded-For` entry. Only set it behind a proxy |
| `LOG_LEVEL`            | `info`                                                             | Tracing filter level                     |

## Operations

- **Graceful shutdown**: in-flight requests drain before the process exits.
- **Request-ID propagation**: each request gets an ID carried on logs/spans.
- **gzip**: response compression where the client accepts it.
- **Timeouts**: 30s API timeout; 12s for the queries of the dashboard.
- **Panic recovery**: any handler panic is caught and returns a 500 envelope.
- **Prometheus**: `/metrics` exposes counters; HTTP requests are labeled by
  method, matched route template and status.
- **Offline build**: `cargo build --release` needs no `DATABASE_URL` (no
  `query!` macros). Future CI SQL checks can use `cargo sqlx prepare` to emit
  offline `.sqlx` metadata.
- **Tests**: unit tests inline per module (`#[cfg(test)]` in `src/*.rs`);
  integration tests in `tests/` cover pure contract pieces (serialization,
  parsing, metrics) with no DB.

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
- **Read/write/idle HTTP timeouts** are accepted by config but not enforced by
  axum; kept purely for parity with the Go config surface.

## Database

### Schema layout (multi-schema)

Migrations live in `migrations/unified/` and apply in order. The schema is
split by concern:

| Schema    | Objects                                            | Migration      |
| --------- | -------------------------------------------------- | -------------- |
| `core`    | `schema_migrations`, `version_info`, extensions     | `0001_core`    |
| `games`   | `game_registry`, `game_settings`                    | `0002_games`   |
| `analytics` | `events` (partitioned), `sessions`, `players`     | `0003_analytics`, `0008_sessions` |
| `reporting` | `days`: totals of days whose sessions are deleted  | `0008_sessions` |
| (partition mgmt) | `create_event_partition()` helper + monthly partitions | `0005_partitions` |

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
### PgBouncer & COPY compatibility

PgBouncer (v1.24+, transaction pooling) **does** support `COPY FROM STDIN`
through the standard PostgreSQL wire protocol. No special routing to a direct DB
connection is required for ingestion.

`MIGRATION_DATABASE_URL` is provided as an optional env variable (similar to
Prisma's `DIRECT_DATABASE_URL`) for DDL operations that should bypass PgBouncer
(e.g. migrations that use advisory locks or session-level features). If
unspecified, migrations run over the same DSN as the application pool.

| DSN variable            | Points to  | Used for                                       |
| ----------------------- | ---------- | ---------------------------------------------- |
| `DATABASE_URL`          | PgBouncer  | All runtime queries (reads, COPY ingestion)    |
| `MIGRATION_DATABASE_URL`| Direct PG  | `sqlx::migrate!` DDL only (falls back to `DATABASE_URL`) |