# SW Analytics — Monorepo Plan

## Goal

Single repository containing the Rust analytics API, SvelteKit dashboard, and shared
OpenAPI contract. One source of truth for types, one build pipeline, one CI system.

## Repository Layout

```
sw-analytics/
├── apps/
│   ├── api/                  # Rust analytics server (current sw-analytics-rs, moved here)
│   └── web/                  # SvelteKit dashboard
├── packages/
│   └── api-client/           # Generated TypeScript client from OpenAPI spec
├── migrations/
│   └── unified/              # SQL migrations (shared across apps)
├── docs/
│   ├── ARCHITECTURE.md
│   └── MONOPLAN.md
├── turbo.json                # Turborepo pipeline config
├── package.json              # Root workspace (Bun)
└── Makefile                  # Orchestrator (build, dev, gen-api, test)
```

## Technology Stack

| Layer           | Choice                         | Why                                                                 |
| --------------- | ------------------------------ | ------------------------------------------------------------------- |
| Package manager | **Bun** workspaces             | 2-10x faster installs, built-in TS, bytecode compilation           |
| Monorepo        | **Turborepo**                  | Rust-based, fast caching, workspace-aware builds                    |
| API             | **Rust** (axum + sqlx)         | Already built, high-performance                                     |
| Dashboard       | **SvelteKit**                  | SSR, small bundles, fast DX, you chose it                           |
| OpenAPI source  | **utoipa** (Rust crate)        | Derives OpenAPI spec from handler types — no hand-written YAML      |
| TS codegen      | **openapi-typescript**         | Generates TypeScript types + client from OpenAPI spec               |
| Validation      | **Zod** (dashboard)            | Runtime validation, infers types from schemas                       |
| Formatting      | **Biome**                      | Rust-based, replaces ESLint + Prettier, single binary               |
| Testing         | **cargo test** + **vitest**    | Rust unit/integration tests + TS browser tests                      |
| CI              | **GitHub Actions**             | Standard, good monorepo support                                     |

### Why Bun over pnpm

| Metric                | pnpm + Node.js | Bun       | Improvement |
| --------------------- | -------------- | --------- | ----------- |
| Package install       | Baseline       | 2-10x     | Bun         |
| Build (Bunup vs tsdown)| ~200ms-1s     | ~37ms     | 5-25x       |
| Test execution        | Baseline       | ~2x       | Bun         |
| Lint + format         | ~3-5s          | ~200ms    | 10-25x      |
| Dev server startup    | ~50ms          | ~5ms      | 10x         |

Bun 1.4 (stable Aug 2026): 50% faster startup, 5x lower idle CPU, 35% less memory.
Built-in workspace support, bytecode compilation for CLIs, standalone executables.

## OpenAPI Type Flow

```
Rust structs (utoipa derive)
        ↓
   OpenAPI 3.1 spec (openapi.yaml)
        ↓
   TypeScript types + client (openapi-typescript)
        ↓
   packages/api-client/ (imported by apps/web/)
```

### Rust side (apps/api/)

Add `utoipa` derive macros to existing model types:

```rust
#[derive(Serialize, Deserialize, ToSchema)]
pub struct GameStats {
    pub game_id: String,
    pub total_events: i64,
    // ...
}
```

Add `#[utoipa::path]` to handler functions. A thin `gen-openapi` binary exports the spec:

```bash
cd apps/api && cargo run --bin gen-openapi > ../../packages/api-client/openapi.yaml
```

### TypeScript side (packages/api-client/)

`openapi-typescript` reads the spec and generates:

```bash
cd packages/api-client && bun run generate
# → src/types.ts (all interfaces)
# → src/client.ts (typed fetch functions)
```
The SvelteKit dashboard imports directly:

```svelte
<script>
  import type { GameStats } from "@sw-analytics/api-client";
  import { client } from "@sw-analytics/api-client";
  const stats = await client.getStats({ game_id: "space_rogue" });
</script>
```

### Contract enforcement

- **CI gate**: `make gen-api` regenerates types, `git diff` fails if spec drifts
- **Rust is source of truth**: changing a field in Rust auto-propagates to TypeScript
- **Breaking changes caught at compile time**: TypeScript compiler rejects mismatches

## Makefile orchestrator

```makefile
dev:          # Start both API and web in parallel
dev-api:      # cargo watch -x run (Rust API)
dev-web:      # bun dev (SvelteKit)
gen-api:      # Rust → OpenAPI → TypeScript types
build:        # cargo build --release + bun run build
test:         # cargo test + bun test
lint:         # clippy + biome check
```

## Turborepo pipeline (turbo.json)

```json
{
  "tasks": {
    "build": { "dependsOn": ["^build"], "outputs": ["dist/**"] },
    "dev": { "persistent": true, "cache": false },
    "test": { "dependsOn": ["build"] },
    "gen-api": { "outputs": ["packages/api-client/src/**"] }
  }
}
```

## What goes where

| What                          | Location                        | Notes                                  |
| ----------------------------- | ------------------------------- | -------------------------------------- |
| Analytics API (Rust)          | `apps/api/`                     | Current sw-analytics-rs moved here     |
| Dashboard (SvelteKit)         | `apps/web/`                     | New — server-rendered admin UI         |
| Generated TS types + client   | `packages/api-client/`          | Auto-generated, never hand-edit        |
| SQL migrations                | `migrations/unified/`           | Shared, both apps read                 |
| OpenAPI spec                  | `packages/api-client/openapi.json` | Generated, checked into git      |
| Architecture docs             | `docs/ARCHITECTURE.md`          | Single source of truth                 |

## Why this is efficient

1. **Single source of truth** — Rust types define the contract, TypeScript consumes it
2. **Zero hand-written type definitions** — everything generated from Rust code
3. **Fast builds** — Turborepo caches Rust and TS builds independently
4. **No type drift** — CI catches spec changes that aren't propagated
5. **Bun** — 2-10x faster installs, built-in TS, bytecode compilation
6. **Biome** — single binary replaces ESLint + Prettier, 10-35x faster
7. **SvelteKit** — SSR for dashboard (fast initial load), small client bundles, good DX

## Migration path

1. Create monorepo structure
2. Move `sw-analytics-rs/` → `apps/api/`
3. Add `utoipa` to Rust API (derive macros on model types)
4. Create `gen-openapi` binary
5. Scaffold SvelteKit app in `apps/web/`
6. Generate `packages/api-client/` from OpenAPI spec
7. Build dashboard pages consuming generated types
8. Add Turborepo + Bun workspace config
9. Add Makefile orchestrator

## Architecture decisions

### BFF pattern: SvelteKit SSR IS the BFF

SvelteKit's `+page.server.ts` acts as the BFF. The flow is:
```
Browser → SvelteKit server (SSR) → Rust API → DB
```
This is standard and recommended. No extra microservice. The SvelteKit server IS the BFF — it runs on the server, fetches from the Rust API, renders HTML. Same-origin, no CORS needed.

### Protocol choices (future-proof)

| Protocol     | Use case                          | Status       |
| ------------ | --------------------------------- | ------------ |
| REST + JSON  | External API (game clients)       | **Current**  |
| gRPC         | Internal service-to-service       | Future       |
| MessagePack  | Bandwidth-sensitive clients       | Future       |
| WebSocket    | Real-time dashboard updates       | Future       |
| SSE          | Server-sent events (fallback)     | Future       |

**Recommendation:** Start with REST + JSON (current). Add protocols as needed:
- **MessagePack:** Add as optional `Accept` header for bandwidth-sensitive game clients
- **gRPC:** Add if you split into microservices (internal communication)
- **WebSocket:** Add for real-time dashboard updates (live event streaming)
- **SSE:** Fallback for WebSocket-unfriendly environments

The monorepo structure supports adding these without restructuring.

### Scalar (API docs/testing)

Add Scalar to serve OpenAPI docs at `/docs` endpoint. Embed in SvelteKit or serve from Rust. Provides interactive API explorer for testing. Use `utoipa` to generate spec, Scalar to render it.

### Security considerations

| Layer           | Approach                                  | Notes                                      |
| --------------- | ----------------------------------------- | ------------------------------------------ |
| Game client auth | `X-Game-Key` header (already implemented) | Shared secret, rotated quarterly          |
| Dashboard auth   | Session-based or API key                  | Simple for single-user admin               |
| Rate limiting    | Cloudflare edge + `tower` middleware       | Per-IP, per-game-key                        |
| CORS             | Configurable per environment              | Allow localhost in dev, restrict in prod   |
| Input validation | `serde` + `sqlx` parameterized queries   | Already in place (no raw SQL)               |
| HTTPS/TLS        | Cloudflare (terminates TLS)               | Origin never exposed directly              |
| Roles            | RBAC for dashboard viewers                | Admin, viewer, read-only                   |
| Secrets          | Env vars, never in code or git            | `DATABASE_URL`, `API_KEY`, etc.            |

### Cloudflare integration

Since you always use Cloudflare as CDN/proxy:

1. **Trust Cloudflare IPs** for `X-Forwarded-For`:
   ```rust
   // In axum, trust Cloudflare IPv4/IPv6 ranges
   let trusted_proxies = vec![
       "173.245.48.0/20", "103.21.244.0/22", "103.22.200.0/22",
       "103.31.4.0/22", "141.101.64.0/18", "108.162.192.0/18",
       "190.93.240.0/20", "188.114.96.0/20", "197.234.240.0/22",
       "198.41.128.0/17", "162.158.0.0/15", "104.16.0.0/13",
       "104.24.0.0/14", "172.64.0.0/13", "131.0.72.0/22",
   ];
   ```

2. **Security headers** (set in Cloudflare or app):
   - `Strict-Transport-Security: max-age=31536000; includeSubDomains`
   - `X-Content-Type-Options: nosniff`
   - `X-Frame-Options: DENY`
   - `Referrer-Policy: strict-origin-when-cross-origin`

3. **Cloudflare features** to enable:
   - **WAF** (Web Application Firewall) for bot protection
   - **Rate Limiting** at edge (cheaper than app-level)
   - **Cache Rules** for static assets
   - **Page Rules** for specific paths (e.g., `/api/*` bypass cache)
   - **Brotli compression** (Cloudflare supports it natively)

4. **Origin rules**: Cloudflare → origin (your server). Never expose origin IP directly.

### Environment configuration

Standard env var pattern. Make all service URLs configurable:

| Variable                  | Default                         | Notes                                    |
| ------------------------- | ------------------------------- | ---------------------------------------- |
| `DATABASE_URL`            | `postgres://...localhost:5432`  | Direct PG (migrations)                   |
| `MIGRATION_DATABASE_URL`  | Falls back to `DATABASE_URL`    | Direct PG for DDL                        |
| `API_BASE_URL`            | `http://localhost:8080`         | Self-reference for health checks         |

Same Docker image works everywhere. Just change env vars:
- **Local:** `DATABASE_URL=postgres://...localhost:5432`
- **Swarm:** `DATABASE_URL=postgres://...swarm-pg:5432`
- **ECS:** `DATABASE_URL=postgres://...ecs-pg:5432`

### PostgreSQL as cache (no Redis)

**Verdict: Skip Redis. Use PostgreSQL 18 features.**

PostgreSQL 18 has features that make Redis redundant for most caching use cases:

| Feature                   | Use case                          | Performance                     |
| ------------------------- | --------------------------------- | ------------------------------- |
| Materialized views        | Pre-computed aggregates           | 0.8ms avg (vs Redis 0.6ms)      |
| UNLOGGED tables           | Ephemeral session/cache data      | Close to Redis throughput        |
| Covering indexes          | Hot data reads                    | Served from shared_buffers       |
| Async I/O (io_uring)      | Sequential scans                  | 3x faster than PG 17            |
| B-tree skip scans         | Multi-column index usage          | Better index utilization         |
| LISTEN/NOTIFY             | Pub/sub (lightweight)             | 2-5ms latency                   |
| SKIP LOCKED               | Job queues                        | 0.3ms per operation              |
| JSONB + GIN indexes       | Semi-structured data              | 1.6ms vs Redis 0.8ms            |

**Decision matrix:**

| Use case                        | Use PostgreSQL | Use Redis |
| ------------------------------- | -------------- | --------- |
| Caching (simple key-value)      | ✅              | ❌         |
| Session storage                 | ✅              | ❌         |
| Pre-computed aggregates         | ✅              | ❌         |
| Job queues                      | ✅              | ❌         |
| Pub/sub (lightweight)           | ✅              | ❌         |
| Rate limiting                   | ✅              | ❌         |
| Sub-ms latency critical         | ❌              | ✅         |
| 100k+ ops/sec                   | ❌              | ✅         |
| Distributed locks               | ❌              | ✅         |
| Real-time fanout (1000+ subs)   | ❌              | ✅         |

For this analytics project: **PostgreSQL 18 is sufficient.** No Redis needed.

### Compression (brotli, zstd, gzip)

**Enable all three** via `tower-http` `CompressionLayer`:

| Algorithm | Best for                        | Ratio vs gzip | Speed vs gzip |
| --------- | ------------------------------- | ------------- | ------------- |
| Brotli    | Static assets (pre-compressed)  | 15-25% better | 10-50x slower at high levels |
| Zstd      | Dynamic content (API responses) | 8% better     | 3-5x faster   |
| Gzip      | Fallback (legacy clients)       | Baseline      | Baseline      |

**Recommendation for this project:**

1. **Static assets:** Pre-compress with brotli at level 11 (during build)
2. **Dynamic API responses:** Use zstd at level 3 (fast, good ratio)
3. **Fallback:** gzip for clients that don't support brotli/zstd

**Implementation in axum:**
```rust
use tower_http::compression::CompressionLayer;

let app = Router::new()
    // ... routes ...
    .layer(
        CompressionLayer::new()
            .gzip(true)
            .br(true)
            .zstd(true)
            .compress_when(SizeAbove::new(1024))  // Skip small payloads
    );
```

**Cloudflare handles compression at edge** — your origin can still compress, Cloudflare will use the best available or its own compression.

## Future features (game client integration)

### Offline-first architecture

Critical for games — players may have intermittent connectivity. The system must work without internet:

1. **Local event queue:** Game client queues events locally when offline
2. **Sync on reconnect:** Batch upload when connection restored
3. **Conflict resolution:** Last-write-wins or merge strategies
4. **Local storage:** SQLite or similar for offline data persistence

### Online dashboard settings

Future: Dashboard can flip settings that sync to connected players:
- Game difficulty, event rates, A/B test variants
- Push config changes to connected clients
- Fallback to local defaults when offline

### Player connection sync

- Players connect → receive latest config
- Config changes → push to connected players
- Offline players → receive on next connect
- Uninterruptible: Local defaults always work

### Monetization potential

**Mobile app with AdMob ads:**
- Primary revenue: AdMob interstitial/banner ads in the Godot game
- Optional: Ads on the analytics dashboard website (personal earnings)
- This is separate from the analytics SaaS model

**Analytics platform monetization:**
- SaaS model: Free tier (100K events/month), Pro tier (unlimited), Enterprise
- Open source core + paid managed cloud
- Key differentiator: Offline-first, Godot-native, self-hostable

**Godot ecosystem fit:**
- Godot needs good analytics (Unity has built-in, Godot doesn't)
- First-mover advantage in Godot ecosystem
- Plugin marketplace distribution
- Community support + premium tiers
