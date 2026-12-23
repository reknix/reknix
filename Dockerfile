# syntax=docker/dockerfile:1

# The dashboard
FROM oven/bun:1-alpine AS web
WORKDIR /src
COPY package.json bun.lock turbo.json ./
COPY apps/web apps/web
COPY packages packages
RUN bun install --frozen-lockfile && bun --cwd apps/web run build

# The server, one static binary with the dashboard inside
FROM rust:1-alpine AS api
RUN apk add --no-cache musl-dev cmake make perl
WORKDIR /src
COPY apps/api apps/api
COPY --from=web /src/apps/web/build apps/web/build
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/apps/api/target \
    cargo build --release --locked --manifest-path apps/api/Cargo.toml --bin sw-analytics-rs \
    && cp apps/api/target/release/sw-analytics-rs /reknix

# Alpine instead of an empty image: its wget runs the health check
FROM alpine:3.24
RUN apk add --no-cache ca-certificates
COPY LICENSE /LICENSE
COPY --from=api /reknix /usr/local/bin/reknix
USER nobody
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=3s --start-period=30s --start-interval=1s \
    CMD wget -q -O /dev/null http://127.0.0.1:8080/health
CMD ["reknix"]
