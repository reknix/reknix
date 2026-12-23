# Contributing

Bug reports and pull requests are welcome. For a bigger change, open an issue
first, so nobody builds something that does not fit.

## Setup

You need Rust 1.94 or newer, [Bun](https://bun.sh) and PostgreSQL 18. The
[README](README.md) shows how to start the server and the dashboard.

## Before you open a pull request

| Command | What it does |
| ------- | ------------ |
| `make fmt` | Formats the Rust and web code |
| `make lint` | Checks Rust and web formatting, Rust mistakes and web types |
| `make test` | Rust and web tests that need no database |
| `make gen-api` | Updates the API client. Needed after a change to an endpoint |

The database tests need an empty PostgreSQL 18:

```bash
TEST_DATABASE_URL=postgres://postgres:test@localhost:5432/postgres \
  cargo test --manifest-path apps/api/Cargo.toml -- --include-ignored
```

The browser test, `bun run test:e2e` in `apps/web`, needs
`bunx playwright install chromium`, a server with `ADMIN_KEY=read` that has the built
dashboard, and a game with events.

`make lint`, `make test` and `make gen-api` run `bun install` first.

On every pull request GitHub checks all of this, with the database tests. It also
tests the Godot add-on (on Godot 4.4, and against a real server), the dashboard in a
browser, and the Docker install (`tests/docker.sh`).

A change in `sdks/core` or `sdks/c` also tests both on Linux, Windows and macOS. If
GitHub has no free Mac, it cancels the macOS job: run it again later.

## Releases

Push a tag such as `v1.2.3` on a commit of `main`. GitHub runs the CI checks, tests
both images and publishes them. The SDK tests are not part of a release, so check that
they passed on `main`. `latest` moves only for the highest version
without a `-` suffix.

## Guidelines

- One topic for each pull request, with a test for what it changes.
- Titles look like `fix(api): short description` (`feat`, `fix`, `perf`, `docs`, `chore`).
- Never edit a migration that is already on `main`. Add a new one.
- Say why in [docs/DECISIONS.md](docs/DECISIONS.md) when you choose between designs,
  and measure before you claim that something is faster.

## Licenses

The server and dashboard are AGPL-3.0, the SDKs in `sdks/` are MIT. Your
contribution gets the license of the part you change.
