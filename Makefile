.PHONY: help fmt fmt-check lint test test-rust-selected engine-bins test-node test-bun build check desktop-dist test-price-script caps-check test-caps-script sleeps-check test-sleeps-script engine-guard-check test-engine-guard-script owner-packets-check test-owner-packets-script no-engine-check test-no-engine-script engine-freeze-check test-engine-freeze-script capgen capgen-check test-capgen-coverage-script

NODE_TESTS := $(filter-out $(NODE_TESTS_EXCLUDE),$(shell find apps crates scripts \( -name node_modules -o -name target -o -name dist \) -prune -o \( -name '*.test.mjs' -o -name '*.test.cjs' \) -type f -print | LC_ALL=C sort))
BUN_TESTS := $(filter-out $(BUN_TESTS_EXCLUDE),$(shell find scripts -name '*.test.ts' -type f -print | LC_ALL=C sort))
ENGINE_TESTS := $(filter-out $(ENGINE_TESTS_EXCLUDE),$(basename $(notdir $(wildcard crates/crazyagent/tests/*.rs))))
ROWS = $(foreach test,$(1),$(if $(findstring ::,$(test)),$(test),$(if $(findstring /,$(test)),$(notdir $(test)))))
MODEL_SERVER_ROW := every_model_server_scenario_matches_its_2_4_2_capture
ENGINE_ROWS_EXCLUDE := $(call ROWS,$(ENGINE_TESTS_EXCLUDE)) $(MODEL_SERVER_ROW)
DESKTOP_TESTS := $(filter-out $(DESKTOP_TESTS_EXCLUDE),$(basename $(notdir $(wildcard apps/desktop/src-tauri/tests/*.rs))))
DESKTOP_ROWS_EXCLUDE := $(call ROWS,$(DESKTOP_TESTS_EXCLUDE))
BUN ?= $(shell command -v bun)
RCLI_SDK ?= $(CURDIR)/.local-state/tools/rcli-source

CAPGEN := cargo run -q --locked --offline -p crazyagent-capgen --bin capgen --
SDK := crates/sdk

DEBUG_DIR := $(or $(CARGO_TARGET_DIR),$(CURDIR)/target)/debug

test test-rust-selected: export CRAZYAGENT_TEST_NATIVE_AUTH_HOST = $(DEBUG_DIR)/crazyagent

help:
	@printf '%s\n' 'make check      Format check, lint, test, build, test again' 'make test       Run the real Rust, Node and Bun test suites' 'make test-rust-selected  Run the engine and desktop unit tests and test targets minus ENGINE_TESTS_EXCLUDE and DESKTOP_TESTS_EXCLUDE (targets, module::rows and target/rows)' 'make test-node  Run every first-party node:test file' 'make test-bun   Run the rcli host bun:test files' 'make build      Build the Rust workspace offline' 'make desktop-dist  Build the desktop frontend the desktop crate embeds' 'make fmt        Format Rust source' 'make lint       Check Rust warnings'

fmt:
	cargo fmt --all

fmt-check:
	cargo fmt --all -- --check

lint: desktop-dist
	cargo clippy --workspace --all-targets --locked --offline -- -D warnings

test: desktop-dist engine-bins
	cargo test --workspace --locked --offline -- --exact --skip $(MODEL_SERVER_ROW)
	$(MAKE) test-node
	$(MAKE) test-bun

engine-bins:
	cargo build -p crazyagent --bin crazyagent --bin crazyagent-landlock --locked --offline
	mkdir -p $(DEBUG_DIR)/deps
	install -m 0755 $(DEBUG_DIR)/crazyagent-landlock $(DEBUG_DIR)/deps/crazyagent-landlock

test-rust-selected: desktop-dist engine-bins
	cargo build -p crazyagent-desktop --bin crazyagent-desktop --locked --offline
	status=0; \
	cargo test -p crazyagent --locked --offline --no-fail-fast --lib --bins $(foreach test,$(ENGINE_TESTS),--test $(test))$(if $(ENGINE_ROWS_EXCLUDE), -- --exact $(foreach row,$(ENGINE_ROWS_EXCLUDE),--skip $(row))) || status=$$?; \
	cargo test -p crazyagent-desktop --locked --offline --no-fail-fast --lib --bins $(foreach test,$(DESKTOP_TESTS),--test $(test))$(if $(DESKTOP_ROWS_EXCLUDE), -- --exact $(foreach row,$(DESKTOP_ROWS_EXCLUDE),--skip $(row))) || status=$$?; \
	cargo test -p crazyagent-linux-supervisor --locked --offline --no-fail-fast || status=$$?; \
	exit $$status

test-price-script:
	python3 -B -I scripts/usage/test_refresh_prices.py

caps-check:
	node scripts/quality/caps.mjs

test-caps-script:
	node --test scripts/quality/caps.test.mjs

test-capgen-coverage-script:
	node --test scripts/quality/capgen-coverage.test.mjs

sleeps-check:
	node scripts/quality/sleeps.mjs

test-sleeps-script:
	node --test scripts/quality/sleeps.test.mjs

engine-guard-check:
	node scripts/quality/engine-guard.mjs

test-engine-guard-script:
	node --test scripts/quality/engine-guard.test.mjs scripts/quality/engine-guard-modules.test.mjs

owner-packets-check:
	node scripts/quality/owner-packets.mjs

test-owner-packets-script:
	node --test scripts/quality/owner-packets.test.mjs

no-engine-check:
	node scripts/quality/no-engine.mjs

test-no-engine-script:
	node --test scripts/quality/no-engine.test.mjs

engine-freeze-check:
	node scripts/quality/engine-freeze.mjs

test-engine-freeze-script:
	node --test scripts/quality/engine-freeze.test.mjs

capgen:
	$(CAPGEN) --write $(SDK)/caps $(SDK)/rust/src/generated
	$(CAPGEN) --write-ts $(SDK)/caps $(SDK)/ts/src/generated
	$(CAPGEN) --write-wit $(SDK)/caps $(SDK)/wit
	$(CAPGEN) --write-host $(SDK)/caps $(SDK)/host/src/generated
	$(CAPGEN) --write-permissions $(SDK)/caps plugins crates/kernel/plugin_host/src/generated
	$(CAPGEN) --write-served $(SDK)/caps plugins apps/host/src/generated_served

capgen-check:
	$(CAPGEN) --check $(SDK)/caps $(SDK)/rust/src/generated
	$(CAPGEN) --check-ts $(SDK)/caps $(SDK)/ts/src/generated
	$(CAPGEN) --check-wit $(SDK)/caps $(SDK)/wit
	$(CAPGEN) --check-host $(SDK)/caps $(SDK)/host/src/generated
	$(CAPGEN) --check-permissions $(SDK)/caps plugins crates/kernel/plugin_host/src/generated
	$(CAPGEN) --check-served $(SDK)/caps plugins apps/host/src/generated_served
	$(CAPGEN) --check $(SDK)/capgen/fixture_served $(SDK)/rust/src/fixture_served
	$(CAPGEN) --check $(SDK)/capgen/fixture_two $(SDK)/rust/src/fixture_two
	$(CAPGEN) --check $(SDK)/capgen/fixture_wire $(SDK)/rust/src/fixture_wire
	$(CAPGEN) --check-test-host $(SDK)/capgen/fixture_served $(SDK)/host/src/fixture_served
	for folder in fixture fixture_two fixture_wire; do $(CAPGEN) --check-ts $(SDK)/capgen/$$folder $(SDK)/ts/src/$$folder || exit 1; done
	$(CAPGEN) --check-module $(SDK)/capgen/fixture/fixture.cap $(SDK)/rust/src/fixture_generated.rs
	set -eu; tmp=$$(mktemp -d); trap 'rm -rf "$$tmp"' EXIT; \
	for pair in fixture/fixture.wit fixture_two/sdk.wit fixture_wire/sdk.wit; do \
	  folder=$${pair%%/*}; mkdir -p "$$tmp/$$folder"; \
	  $(CAPGEN) --write-wit $(SDK)/capgen/$$folder "$$tmp/$$folder"; \
	  cmp "$$tmp/$$folder/sdk.wit" $(SDK)/capgen/$$pair; \
	done

test-node:
	CRAZYAGENT_BUN="$(BUN)" CRAZYAGENT_RCLI_SDK="$(RCLI_SDK)" node --test --test-timeout=15000 $(NODE_TEST_ARGS) $(NODE_TESTS)

test-bun:
	@test -n "$(BUN)" || { echo 'test-bun: unavailable: bun is not on PATH; set BUN=/path/to/bun' >&2; exit 2; }
	@test -d "$(CURDIR)/.local-state/tools/rcli-source/node_modules" || { echo 'test-bun: unavailable: .local-state/tools/rcli-source is not the pinned Backboard-R-CLI checkout with installed node_modules' >&2; exit 2; }
	"$(BUN)" test $(BUN_TEST_ARGS) $(BUN_TESTS)

build: desktop-dist
	cargo build --workspace --locked --offline

desktop-dist:
	npm --prefix apps/desktop run build

check:
	$(MAKE) fmt-check
	$(MAKE) lint
	$(MAKE) test-price-script
	$(MAKE) test
	$(MAKE) build
	$(MAKE) test
