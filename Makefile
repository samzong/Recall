CARGO := cargo
export CARGO_BUILD_WARNINGS := deny
export RUSTDOCFLAGS := -Dwarnings

BOLD  := \033[1m
CYAN  := \033[36m
GREEN := \033[32m
RESET := \033[0m

.DEFAULT_GOAL := help

# ── Build ────────────────────────────────────────────────────────────────────

.PHONY: build release

build: ## Debug build
	$(CARGO) build --locked

release: ## Release build (LTO + strip)
	$(CARGO) build --locked --release

# ── Quality ──────────────────────────────────────────────────────────────────

.PHONY: check audit test lint fmt workflows

check: ## Full quality gate — dependency audit, format, lint, test
	$(CARGO) metadata --locked --format-version 1 > /dev/null
	$(MAKE) audit
	typos
	$(MAKE) workflows
	$(CARGO) fmt --all -- --check
	$(MAKE) lint
	$(MAKE) doc
	$(MAKE) test
	$(CARGO) build --locked --workspace
	python3 scripts/check-contracts target/debug/recall
	@printf '\n$(GREEN)  ✓ All checks passed$(RESET)\n\n'

audit: ## Check dependency policy and usage
	python3 -c 'import sys, tomllib; sys.exit("Remove advisory exceptions from deny.toml") if tomllib.load(open("deny.toml", "rb"))["advisories"]["ignore"] else None'
	$(CARGO) deny --locked check -D warnings
	$(CARGO) shear --locked

workflows:
	actionlint .github/workflows/*.yml
	zizmor --offline .github
	python3 scripts/ci-plan --self-test
	python3 scripts/run-tests --self-test

test: ## Run tests
	$(CARGO) test --locked --workspace

lint: ## Run clippy
	$(CARGO) clippy --locked --workspace --all-targets -- -D warnings
	$(CARGO) clippy --locked --workspace --all-targets --all-features -- -D warnings

fmt: ## Format code
	$(CARGO) fmt --all

# ── Benchmarks ───────────────────────────────────────────────────────────────

.PHONY: bench

bench: ## Run local benchmarks
	$(CARGO) bench --locked --features bench --bench recall

# ── Documentation ────────────────────────────────────────────────────────────

.PHONY: doc

doc: ## Generate API documentation
	$(CARGO) doc --locked --workspace --no-deps --all-features --document-private-items

# ── Install ──────────────────────────────────────────────────────────────────

.PHONY: install uninstall

install: ## Install binaries to ~/.cargo/bin
	$(CARGO) install --path . --locked --profile local
	@if [ -d "$(HOME)/.zsh/completions" ]; then \
		"$(HOME)/.cargo/bin/recall" completions zsh > "$(HOME)/.zsh/completions/_recall"; \
		printf '$(GREEN)  ✓ Updated ~/.zsh/completions/_recall$(RESET)\n'; \
	fi

uninstall: ## Remove installed binaries
	$(CARGO) uninstall recall

# ── Run ──────────────────────────────────────────────────────────────────────

.PHONY: run sync search

run: ## Launch TUI
	$(CARGO) run --locked

sync: ## Incremental sync (use FORCE=1 to reprocess all)
	$(CARGO) run --locked -- sync $(if $(FORCE),--force,)

search: ## Search sessions (Q="query")
	@test -n "$(Q)" || { printf 'Usage: make search Q="query"\n'; exit 1; }
	$(CARGO) run --locked -- search "$(Q)"

# ── Release ──────────────────────────────────────────────────────────────────

.PHONY: release-patch release-minor release-major release-rc release-version release-tag

release-patch: ## Preview a patch PR (EXECUTE=1 creates the local branch and commit)
release-minor: ## Preview a minor PR (EXECUTE=1 creates the local branch and commit)
release-major: ## Preview a major PR (EXECUTE=1 creates the local branch and commit)
release-rc: ## Preview an RC PR (EXECUTE=1 creates the local branch and commit)
release-patch release-minor release-major release-rc:
	@scripts/release-pr prepare $(@:release-%=%)

release-version: ## Preview a PR for VERSION (EXECUTE=1 creates the local branch and commit)
	@scripts/release-pr prepare "$$VERSION"

release-tag: ## Validate VERSION at the merged SHA (EXECUTE=1 creates and pushes the tag)
	@scripts/release-pr tag --version "$$VERSION" --sha "$$SHA"

# ── Maintenance ──────────────────────────────────────────────────────────────

.PHONY: clean

clean: ## Remove build artifacts
	$(CARGO) clean

# ── Help ─────────────────────────────────────────────────────────────────────

.PHONY: help

help: ## Show available targets
	@awk 'BEGIN {FS = ":.*## "; printf "\n$(BOLD)Recall$(RESET) — local-first AI session search\n"} \
		/^# ── / {n = $$0; gsub(/(^# ── | (─)+$$)/, "", n); printf "\n$(BOLD)%s$(RESET)\n", n} \
		/^[a-zA-Z_-]+:.*## / {printf "  $(CYAN)make %-12s$(RESET) %s\n", $$1, $$2} \
		END {printf "\n"}' $(MAKEFILE_LIST)
