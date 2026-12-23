.PHONY: dev dev-api dev-web build build-web test lint gen-api fmt clean install

dev: install
	$(MAKE) -j2 dev-api dev-web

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
	cargo fmt --check --manifest-path apps/api/Cargo.toml
	cargo clippy --locked --all-targets --manifest-path apps/api/Cargo.toml -- -D warnings
	bun run format:check
	cd apps/web && bun run check

fmt:
	cargo fmt --manifest-path apps/api/Cargo.toml
	bun run format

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
