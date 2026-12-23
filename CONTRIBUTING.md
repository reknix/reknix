# Contributing

Bug reports and pull requests are welcome. For a bigger change, open an issue
first, so nobody builds something that does not fit.

## Setup

You need Rust, [Bun](https://bun.sh) and PostgreSQL 18. The
[README](README.md) shows how to start the server and the dashboard.

## Before you open a pull request

| Command | What it does |
| ------- | ------------ |
| `make fmt` | Formats the Rust and web code |
| `make lint` | Formatting, common mistakes and types |
| `make test` | Tests that need no database |
| `make gen-api` | Updates the API client. Needed after a change to an endpoint |

The database tests need an empty PostgreSQL 18:

```bash
TEST_DATABASE_URL=postgres://postgres:test@localhost:5432/postgres \
  cargo test --manifest-path apps/api/Cargo.toml -- --include-ignored
```

The browser test, `bun run test:e2e` in `apps/web`, needs
`bunx playwright install chromium`, a server with `ADMIN_KEY=read` that has the built
dashboard, and a game with events.

GitHub runs all of this on every pull request, together with the Godot add-on
against a real server and the Docker install.

## Guidelines

- One topic for each pull request, with a test for what it changes.
- Titles look like `fix(api): short description` (`feat`, `fix`, `perf`, `docs`, `chore`).
- Never edit a migration that is already on `main`. Add a new one.
- Say why in [docs/DECISIONS.md](docs/DECISIONS.md) when you choose between designs,
  and measure before you claim that something is faster.

## Licenses

The server and dashboard are AGPL-3.0, the SDKs in `sdks/` are MIT. Your
contribution gets the license of the part you change.
