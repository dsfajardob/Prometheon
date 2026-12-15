SHELL := /bin/sh
export PATH := $(HOME)/.cargo/bin:$(PATH)

HOST ?= 127.0.0.1
PORT ?= 3000
VITE_PORT ?= 5173
DEV_ORIGINS = http://127.0.0.1:$(VITE_PORT),http://localhost:$(VITE_PORT)
DATA_DIR ?= /tmp/prometheon-data
MAX_CONCURRENCY ?= 4

.DEFAULT_GOAL := help
.PHONY: help dev prod dev-desktop prod-desktop build check

help: ## Show available Make targets
	@echo "Prometheon Make targets:"
	@echo "  make dev           Run flow-daemon + Vite hot-reload dev server (http://$(HOST):$(VITE_PORT))"
	@echo "  make prod          Build frontend & run release flow-daemon serving SPA (http://$(HOST):$(PORT))"
	@echo "  make dev-desktop   Run Vite dev server + Tauri v2 desktop window"
	@echo "  make prod-desktop  Build frontend & run release Tauri v2 desktop window"
	@echo "  make build         Build production frontend bundle + release flow-daemon binary"
	@echo "  make check         Run Rust clippy/tests + Specta verify + TS 7 + oxlint + Vitest"
	@echo ""
	@echo "Overrides: HOST=$(HOST) PORT=$(PORT) VITE_PORT=$(VITE_PORT) DATA_DIR=$(DATA_DIR) MAX_CONCURRENCY=$(MAX_CONCURRENCY)"

dev: ## Run flow-daemon and Vite 7 dev server concurrently
	@echo "Building flow-daemon (dev)..."
	cargo build -p flow-daemon
	@echo "Starting Prometheon (dev) -> UI: http://$(HOST):$(VITE_PORT) | API: http://$(HOST):$(PORT) | Data: $(DATA_DIR)"
	@set -e; \
	"$(CURDIR)/target/debug/flow-daemon" \
		--data-dir "$(DATA_DIR)" \
		--host "$(HOST)" \
		--port "$(PORT)" \
		--max-concurrency "$(MAX_CONCURRENCY)" \
		--allowed-origin "$(DEV_ORIGINS)" & \
	DAEMON_PID=$$!; \
	cleanup() { kill $$DAEMON_PID 2>/dev/null || true; wait $$DAEMON_PID 2>/dev/null || true; }; \
	trap cleanup INT TERM EXIT; \
	FLOW_DAEMON_ORIGIN="http://$(HOST):$(PORT)" pnpm --filter @prometheon/canvas exec vite --host "$(HOST)" --port "$(VITE_PORT)"

prod: ## Build production frontend and run release flow-daemon serving the SPA
	@echo "Building Prometheon frontend and release daemon..."
	pnpm run build
	cargo build --release -p flow-daemon
	@echo "Starting Prometheon (prod) -> http://$(HOST):$(PORT) | Data: $(DATA_DIR)"
	"$(CURDIR)/target/release/flow-daemon" \
		--data-dir "$(DATA_DIR)" \
		--host "$(HOST)" \
		--port "$(PORT)" \
		--max-concurrency "$(MAX_CONCURRENCY)" \
		--static-dir "$(CURDIR)/packages/canvas/dist"

dev-desktop: ## Run Tauri v2 desktop shell against Vite dev server
	@echo "Starting Prometheon Desktop (dev) -> Data: $(DATA_DIR)"
	@set -e; \
	pnpm --filter @prometheon/canvas exec vite --host "$(HOST)" --port "$(VITE_PORT)" & \
	VITE_PID=$$!; \
	cleanup() { kill $$VITE_PID 2>/dev/null || true; wait $$VITE_PID 2>/dev/null || true; }; \
	trap cleanup INT TERM EXIT; \
	FLOW_DATA_DIR="$(DATA_DIR)" FLOW_ALLOWED_ORIGINS="$(DEV_ORIGINS)" cargo run -p flow-tauri

prod-desktop: ## Build production frontend and run release Tauri v2 desktop app
	pnpm run build
	FLOW_DATA_DIR="$(DATA_DIR)" cargo run --release -p flow-tauri

build: ## Build production frontend bundle and release daemon binary
	pnpm run build
	cargo build --release -p flow-daemon

check: ## Run full verification suite (Rust + Specta + TS 7 + oxlint + tests)
	cargo clippy --workspace --all-targets -- -D warnings
	pnpm run types:verify
	pnpm exec tsc --build --checkers 4
	pnpm exec oxlint --type-aware
	cargo test --workspace
	pnpm test
