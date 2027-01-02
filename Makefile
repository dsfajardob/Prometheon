SHELL := /bin/sh
# Windows keeps PATH with ';' separators, and rustup's setup puts cargo on it already.
ifneq ($(OS),Windows_NT)
export PATH := $(HOME)/.cargo/bin:$(PATH)
endif

HOST ?= 127.0.0.1
PORT ?= 8421
VITE_PORT ?= 5421
DEV_ORIGINS = http://127.0.0.1:$(VITE_PORT),http://localhost:$(VITE_PORT)
DATA_DIR ?= /tmp/prometheon-data

.DEFAULT_GOAL := help
.PHONY: help dev prod dev-desktop prod-desktop build check check-design check-credentials check-timing

help: ## Show available Make targets
	@echo "Prometheon Make targets:"
	@echo "  make dev           Run flow-daemon + Vite hot-reload dev server (http://$(HOST):$(VITE_PORT))"
	@echo "  make prod          Build frontend & run release flow-daemon serving SPA (http://$(HOST):$(PORT))"
	@echo "  make dev-desktop   Run Vite dev server + Tauri v2 desktop window"
	@echo "  make prod-desktop  Build frontend & run release Tauri v2 desktop window"
	@echo "  make build         Build production frontend bundle + release flow-daemon binary"
	@echo "  make check         Run every offline gate (clippy, Specta, definitions, TS 7, oxlint, tokens, credentials, tests)"
	@echo "  make check-timing  Run the load-sensitive timing tests alone (on an idle machine)"
	@echo ""
	@echo "Overrides: HOST=$(HOST) PORT=$(PORT) VITE_PORT=$(VITE_PORT) DATA_DIR=$(DATA_DIR)"

dev: ## Run flow-daemon and Vite 7 dev server concurrently
	@echo "Building flow-daemon (dev)..."
	cargo build -p flow-daemon
	@echo "Starting Prometheon (dev) -> UI: http://$(HOST):$(VITE_PORT) | API: http://$(HOST):$(PORT) | Data: $(DATA_DIR)"
	@set -e; \
	"$(CURDIR)/target/debug/flow-daemon" \
		--data-dir "$(DATA_DIR)" \
		--host "$(HOST)" \
		--port "$(PORT)" \
		--allowed-origin "$(DEV_ORIGINS)" & \
	DAEMON_PID=$$!; \
	cleanup() { kill $$DAEMON_PID 2>/dev/null || true; wait $$DAEMON_PID 2>/dev/null || true; }; \
	trap cleanup INT TERM EXIT; \
	node "$(CURDIR)/scripts/dev/sync-extensions.mjs" --daemon "http://$(HOST):$(PORT)" || true; \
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

# Every gate CI runs, in the order of scripts/orchestration/gate.sh. No step calls a real CLI:
# the Rust and UI tests drive the fake CLIs in tests/fixtures/, and the timing tests, which
# depend on machine load, are left to `make check-timing`. No browser E2E (EPC-019 ruling).
check: ## Run the full offline verification suite
	cargo clippy --workspace --all-targets -- -D warnings
	pnpm run types:verify
	node scripts/sync-definitions.mjs --check
	node scripts/theme-lint.mjs --strict
	node scripts/check-hardening-guards.mjs
	pnpm exec tsc --build --checkers 4
	pnpm exec oxlint --type-aware --deny-warnings
	$(MAKE) --no-print-directory check-design
	$(MAKE) --no-print-directory check-credentials
	cargo test --workspace --no-fail-fast
	pnpm test
	node --test scripts/benchmark-reference.test.mjs
	node --test scripts/check-hardening-guards.test.mjs

check-design: ## DESIGN.md §6: no raw neutral colours, hex values or transition-all in UI code
	@n=$$(grep -rnE '(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|transition-all' \
		packages/ui/src packages/nodes/src packages/inspectors/src packages/canvas/src \
		--exclude='*.test.ts' --exclude='*.test.tsx' --exclude='styles.css' | wc -l | tr -d ' '); \
	if [ "$$n" = "0" ]; then echo "design tokens ok"; else echo "design tokens: $$n raw colour matches (must be 0)"; exit 1; fi

check-credentials: ## HC2: no credential store in the code, no key-shaped value in shipped config
	@n=$$(grep -rniE 'keychain|keyring|secret[-_ ]?service|libsecret' crates/*/src packages/*/src crates/*/Cargo.toml packages/*/package.json Cargo.toml | wc -l | tr -d ' '); \
	if [ "$$n" != "0" ]; then echo "credentials: $$n lines name a credential store (zero-credential policy)"; exit 1; fi; \
	k=$$(grep -rnoE '(sk-[A-Za-z0-9_-]{20,}|AIza[0-9A-Za-z_-]{30,}|gh[pos]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[bp]-[A-Za-z0-9-]{20,}|AKIA[0-9A-Z]{16})' \
		definitions tests/benchmarks .github | wc -l | tr -d ' '); \
	if [ "$$k" != "0" ]; then echo "credentials: $$k key-shaped values in definitions, benchmarks or workflows"; exit 1; fi; \
	echo "credentials ok"

check-timing: ## Load-sensitive timing tests, one at a time, apart from `make check`
	cargo test -p flow-harnesses --test harness_e2e -- --ignored --test-threads=1 timing_
	cargo test -p flow-daemon --test daemon_integration -- --ignored --test-threads=1 timing_
	cargo test -p flow-daemon --lib -- --ignored --test-threads=1 timing_
