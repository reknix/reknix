# reknix

**Recon your players' moves.**
Open-source, single-node-first analytics for games — ingest high-volume player
events and turn them into retention, progression, and monetization insight.

The "sw-analytics" lineage lives here as part of reknix; `sw-analytics-rs` was
the working codename for the Rust server.

---

## About the name

`reknix` evokes *recon* (reconnaissance) — watching and understanding how
players actually behave. It is an invented, ownable word.

**Naming history / why not "beamr":**

- We shortlisted `beamr` — "beam" = broadcasting telemetry, short and catchy
  (`beamr.io` is available).
- **Caveat:** `beamr.com` is already owned by a large, Emmy-winning video
  technology company (video compression/optimization, large enterprise
  customers). Reusing that name would be a trademark and brand-confusion risk,
  and the `.com` is unobtainable.
- So `reknix` is the primary; `beamr` (`.io`) is only a possible alternative,
  pending community input before final naming.

The internal package/crate names (`sw-analytics`, `@sw-analytics/*`) still use
the codename and are **not** the public brand; only this repo name, this README,
and the description carry the `reknix` branding right now.

---

## What is it

- **`apps/api`** — Rust (axum + sqlx) HTTP server: high-throughput event ingest
  (COPY bulk insert), stats/games/latest-events endpoints, Prometheus metrics,
  compressed responses (gzip/zstd), PostgreSQL 18 + PgBouncer.
  - Static musl binary (~12 MB), mimalloc allocator, advisory-lock leader
    election for the retention worker.
  - OpenAPI 3.1 contract generated with utoipa.
- **`apps/web`** — SvelteKit dashboard.
- **`packages/api-client`** — typed TypeScript client generated from the
  OpenAPI contract (Rust types → TS types).

## Quick start

> Build steps and full setup live in `docs/` (see below). The repo is a
> Bun/Turborepo monorepo: `bun install`, then per-app commands via the
> `Makefile` (`make dev-api`, `make dev-web`, `make build`, `make test`).

## Documentation

| File | Covers |
| ---- | ------ |
| `docs/README.md` | Docs index |
| `docs/ARCHITECTURE.md` | System design, module map, API contract |
| `docs/DECISIONS.md` | Architectural decisions (ADRs) |
| `docs/MONOPLAN.md` | Monorepo layout and tooling (Bun/Turborepo) |
| `LICENSE` | License (placeholder — see file) |

## Repository & license

- Public repo organization: **`github.com/reknix`** — `reknix/reknix` (this,
  AGPL-open-source) + a separate private repo for the SaaS/internal work.
- `reknix` (server) is **AGPL-3.0** to protect the gated SaaS; self-hosting is
  free. The planned game-engine SDKs (Unity/Unreal/Godot/Bevy, not yet added)
  are **MIT**. See `LICENSE` for current status.
