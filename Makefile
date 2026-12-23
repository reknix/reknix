.PHONY: dev dev-api dev-web build build-web test lint gen-api fmt clean install

dev: install
	bun run dev

dev-api:
	cd apps/api && cargo watch -x run

dev-web:
	cd apps/web && bun dev

build: build-web
	cargo build --release --manifest-path apps/api/Cargo.toml

# The server embeds the result, so build it before the server.
build-web: install
	cd apps/web && bun run build

test:
	cargo test --manifest-path apps/api/Cargo.toml
	cd apps/web && bun test

lint:
	cargo clippy --manifest-path apps/api/Cargo.toml -- -D warnings
	cd apps/web && bunx biome check .

fmt:
	cargo fmt --manifest-path apps/api/Cargo.toml
	cd apps/web && bunx biome format --write .

gen-api:
	cd apps/api && cargo run --bin gen-openapi > ../../packages/api-client/openapi.json
	cd packages/api-client && bun run generate

install:
	bun install

clean:
	cargo clean --manifest-path apps/api/Cargo.toml
	rm -rf apps/web/.svelte-kit apps/web/node_modules
	rm -rf packages/api-client/node_modules
	rm -rf node_modules
