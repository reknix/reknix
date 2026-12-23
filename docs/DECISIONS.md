# SW Analytics — Decisions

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

## D-003: Edge-first rate limiting (Cloudflare) + thin origin backstop

- **Context:** Public ingest endpoint; a client always sits behind Cloudflare.
- **Considered:**
  1. **PG-backed distributed limiter at origin** — aggregates across
     instances, but adds a per-request DB round-trip and complexity.
  2. **Edge (Cloudflare) only** — distributed, zero origin cost, but no
     origin defense if traffic bypasses the edge.
  3. **Edge + thin in-memory origin limiter** — edge does the real work; a
     cheap per-instance backstop protects the origin.
- **Chosen:** Edge-first (primary) + **thin per-instance in-memory tower
  limiter** as defense-in-depth. No DB coupling; limiter is a pure
  `tower::Layer`, so it is modular and scales (per-instance is acceptable
  because the edge already enforces the global budget).
- **Status:** planned; implemented as a modular `tower::Layer`.

---

## D-004: Horizontal scaling for the API

- **Context:** Want to scale API replicas horizontally without breaking
  invariants.
- **Findings:**
  - Request path is stateless: handlers hold only PG-backed `Arc<AnalyticsStore>`
    + config. No session/shard state.
  - Writes are idempotent (`INSERT ... ON CONFLICT DO UPDATE`).
  - All instances share one PG18 + PgBouncer.
  - **The retention worker is per-instance and would duplicate archival/delete
    across replicas.**
- **Chosen:** Add a **PostgreSQL advisory-lock leader election** to the
  retention worker. Only the instance holding the lock prunes/archives; the
  rest idle as followers. Uses the dedicated `MIGRATION_DATABASE_URL` (direct
  PG, bypasses PgBouncer transaction-mode, which cannot hold session locks).
  `pg_try_advisory_lock` is non-blocking so followers start instantly.
- **Files:** `apps/api/src/worker.rs` (`LEADER_LOCK_KEY`, `acquire_leadership`),
  `apps/api/src/config.rs` (`DatabaseConfig::migration_dsn`).
- **Note:** per-instance Prometheus counters (D-000 base) are expected; scrape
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

## Performance (planned)

See `docs/PERFORMANCE.md` for benchmark results, to be filled once the release
binary is confirmed:

- default-malloc vs mimalloc on the final binary (the one allocator bet worth
  measuring on *this* workload).
- Optional: Go implementation comparison (currently undecided).
