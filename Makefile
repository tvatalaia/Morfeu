# Atalhos de desenvolvimento. `make check` roda tudo o que a CI roda.
.PHONY: check fmt lint test web-install web-check build run-api worker-check deb

check: fmt-check lint test web-check

fmt:
	cargo fmt --all
	cd web && npm run format

fmt-check:
	cargo fmt --all -- --check

lint:
	cargo clippy --workspace --all-targets -- -D warnings

test:
	cargo test --workspace

web-install:
	cd web && npm ci

web-check:
	cd web && npm run format:check && npm run lint && npm run typecheck && npm test && npm run build

build:
	cargo build --workspace --release
	cd web && npm run build

run-api:
	cargo run -p morfeu-api

worker-check:
	cargo run -q -p morfeu-worker -- check

deb:
	scripts/build-deb.sh
