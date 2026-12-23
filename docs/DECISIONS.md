# reknix — Decisions

Recorded architectural decisions and their rationale. Each entry captures the
context, the decision, and why it was the right option — so future maintainers
can revisit without re-deriving the trade-offs. Entries are lightweight ADRs
(decision: alternative(s) considered → chosen).

---

## D-001: Rust + musl + mimalloc over glibc

- **Context:** We ship a self-contained binary to an Unraid LXC container.
  Building with the Alpine `x86_64-unknown-linux-musl` toolchain yields a
  fully static, portable binary (~2-5 MB) with no runtime libc dependency.
- **Problem:** musl's *default* allocator has coarse-grained lock contention
  under multi-threaded allocation (up to 7-13x slower than glibc in
  concurrency benchmarks). Our ingest path and background player drain
  allocate heavily under concurrent load.
- **Considered:**
  1. **glibc** — best default allocator, but dynamic binary, larger, less
     portable. Drops the static-binary benefit.
  2. **musl + default malloc** — static, but keeps the contention problem.
  3. **musl + mimalloc** — static binary **and** a concurrency-friendly
     allocator.
- **Chosen: musl + mimalloc.** Gated `#[cfg(target_env = "musl")]` so a
  hypothetical glibc build keeps glibc's native allocator. Uses `secure`
  feature (hardened allocator, marginal overhead) for a public-facing
  service.
- **Files:** `apps/api/Cargo.toml` (`[target.'cfg(target_env = "musl")'.dependencies]`),
  `apps/api/src/main.rs` (`#[global_allocator]`).
- **Monetization/scale note:** our workload is I/O- and Postgres-bound, not
  CPU-bound; mimalloc removes a known *latent* bottleneck rather than
  transforming headline throughput. It is a safety net, not a marketing
  number.

---

## D-002: PostgreSQL-native caching instead of Redis

- **Context:** The dashboard needs cached aggregations; we have two possible
  cache backends.
- **Considered:**
  1. **Redis** — fast key/value, but a *second* service to run, secure,
     monitor, and (for multi-instance) cluster. Its strength (distributed
     session state / pub-sub) we don't need.
  2. **PostgreSQL 18 native** — materialized views + `UNLOGGED` tables for
     aggregation caches, shared by every API instance automatically.
- **Chosen: PostgreSQL.** The cached data is *aggregate-derived*, not session
  state, so it belongs in the DB we already run. Removes an entire service,
  keeps consistency across scaled instances (all hit the same PG), and honors
  the "as few moving parts as possible" goal.
- **Status:** done with ordinary tables, see D-005.

---

## D-003: Rate limits in memory at the server

- **Context:** the ingest endpoint is public, and a game key can be taken out of any
  game.
- **Considered:**
  1. **Limits in PostgreSQL** - shared by all instances, but one more trip to the
     database for each request.
  2. **Only at the edge (Cloudflare)** - costs the server nothing, but not every
     self-hosted server has one.
  3. **In memory, for each instance** - no trips and no setup. Several instances allow
     more in total, and a restart forgets the counts.
- **Chosen: in memory.** An edge in front can add its own limits.
- **What counts:** kilobytes for each address and game, because the disk is what an
  attacker can fill. An event costs at least 0.5 KB, and a game has a daily limit too:
  the limit per minute alone would allow about 28 GB a day.
- **Files:** `apps/api/src/limit.rs`, `apps/api/src/handler/ingest.rs`.

---

## D-004: Horizontal scaling for the API

- **Context:** Want to scale API replicas horizontally without breaking
  invariants.
- **Findings:**
  - Request path is stateless: handlers hold only PG-backed `Arc<AnalyticsStore>`
    + config. No session/shard state.
  - A batch is stored whole or not at all. A client that numbers its events can send
    them again to any instance (D-007).
  - All instances share one PG18 + PgBouncer.
  - **The retention worker is per-instance and would duplicate archival/delete
    across replicas.**
- **Chosen:** Add a **PostgreSQL advisory-lock leader election** to the
  retention worker. Only the instance holding the lock prunes/archives; the
  rest idle as followers. Uses the dedicated `MIGRATION_DATABASE_URL` (direct
  PG, bypasses PgBouncer transaction-mode, which cannot hold session locks).
  `pg_try_advisory_lock` is non-blocking so followers start instantly.
- **Files:** `apps/api/src/worker.rs` (`LEADER_LOCK_KEY`, `Leader`),
  `apps/api/src/config.rs` (`DatabaseConfig::migration_dsn`).
- **Note:** per-instance Prometheus counters are expected; scrape
  targets aggregate by job.

---

## D-005: Sessions written at ingest instead of cached aggregates

- **Context:** the dashboard counted raw events on every visit, which gets
  slower with every event, and all history ended with the 90-day retention.
- **Considered:**
  1. **Materialized views** - simple, but each refresh reads all events again,
     and the numbers are old between refreshes.
  2. **Daily counters updated at ingest** - smallest, but distinct players cannot
     be added up over days, and every batch of a game locks the same row.
  3. **One row per session, updated with its events** - always current, a session
     is far smaller than its events, and players, play time and returning players
     all follow from it. Different players write different rows.
- **Chosen: sessions.** Daily totals are saved only when old sessions are deleted.
- **Ingest without COPY:** COPY is the fastest way to load thousands of rows, but
  a batch has at most 100. One `INSERT` from arrays, together with the sessions,
  saves the extra trips and the transaction around them.
- **Measured** on a GitHub runner (4 cores, PostgreSQL 18) with 3 million events,
  before (`dc5b272`) and after: 30 days of players took over 12 s (timeout), now
  0.18 s; ingest went from 2,480 to 2,650 requests of 20 events per second; the
  write-ahead log from 677 to 457 bytes per event. One run each, so take small
  differences as equal.
- **Files:** `apps/api/src/store/sessions.rs`, `apps/api/src/store/stats.rs`,
  `apps/api/migrations/unified/0008_sessions.sql`.

---

## D-006: The archive deletes by id, and months are dropped whole

- **Context:** the worker deleted "everything older than the last archived event".
  Events with the same time, or that arrived during the upload, could be deleted
  without being archived. 10,000 events with one time stopped the cleanup for good.
- **Chosen:** delete exactly the ids that were uploaded, and put the first and last id
  in the file name. A crash between upload and delete can archive an event twice, never
  zero times; the lines have the id to find these.
- **Dropping partitions:** dropping a month costs almost nothing, deleting its rows
  writes each of them again. It needs a short lock on the table, so it gives up after
  2 seconds and tries again an hour later.
- **Files:** `apps/api/src/worker.rs`, `apps/api/src/store/events.rs`.

---

## D-007: Events are numbered in their session

- **Context:** when an answer gets lost, the game sends the batch again and its events
  counted twice. Phones lose their connection often.
- **Considered:**
  1. **An id for each batch** - needs a table with a row for every batch, and its
     cleanup. After a restart a game sends the same events in other batches, so it
     would also have to store which events belonged to which id.
  2. **An id for each event with a unique index** - exact, but it is the largest index
     of the database, and on a partitioned table it must contain the time.
  3. **A rising number in the session** - every batch already updates its session row,
     so that row can keep the highest number: no table, index or extra trip.
- **Chosen: numbers.** Events up to the highest number are skipped, also in another
  batch, after a restart, or when two copies arrive at the same time.
- **What it asks of a client:** one batch at a time, oldest events first. A gap is fine.
  After a crash the SDKs skip 1,000 numbers, because the last events may have been sent
  but not saved.
- **Limits:** events without `seq` or `session_id`, and events from a clock that is more
  than 90 days behind, have no session row to compare with, so they count every time.
- **An older server refuses `seq`**, because it refuses every field it does not know.
  Update the server before the games.
- **Files:** `apps/api/src/store/events.rs`, `apps/api/src/store/sessions.rs`,
  `apps/api/migrations/unified/0010_event_numbers.sql`.
