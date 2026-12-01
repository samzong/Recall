# Recall

Rust CLI/TUI for indexing and searching local AI coding sessions.
Data flow: adapters -> sync -> SQLite -> search -> CLI/TUI.

Read the nested `AGENTS.md` before changing `src/adapters/`, `src/db/`,
`src/tui/`, `extensions/`, or `website/`.
`CLAUDE.md` links to this file; edit this file once.

## Contributing

Repository owners, members, and collaborators are exempt. Everyone else,
including agents acting for a contributor, follows these rules;
`.github/workflows/contribution-gate.yml` checks them on every pull request.

- Work only on an open issue assigned to you. Check `assignees` in
  `gh issue view <issue>`; to claim an unassigned issue, comment `/assign`
  and confirm you then appear in `assignees`. An assignment with no linked
  pull request after 15 days may be released.
- Every pull request resolves an issue assigned to its author: put
  `Closes #<issue>` in the description.
- A human opens the pull request and authors every commit, signing off with
  `git commit -s` using an email linked to their GitHub account. Bot or agent
  accounts must not open the pull request, author commits, or sign off.
- The description has a `## Test evidence` section: the tool and version, OS,
  what you ran against real data or a real installation, the Recall output you
  observed, and what you could not verify. Tests and `make check` alone do not
  count.
- When the check fails, fix the cause, then edit the description or push to
  run it again.

## Build and verify

- `make check` is required before push and is the CI gate: dependency audit,
  format check, workspace Clippy with `--all-targets --features bench`, then
  workspace tests. Install the cargo-audit version pinned in
  `.github/workflows/ci.yml`.
- `make build` builds core; `cargo build -p recall-<name>` builds an extension
  binary. `cargo test <filter>` runs focused core tests.
- Core integration tests belong in `src/integration/`, enabled by `src/lib.rs`;
  `tests/fixtures/` holds data. Do not add root `tests/*.rs` targets.
  Other workspace crates keep their own test layouts.
- Website commands and checks are separate; see `website/AGENTS.md`.

## Merge gate

The `merge-gate` skill maintains this contract. Green checks cover the properties below. Human review covers the remaining decisions.

| Property | Local | CI |
| --- | --- | --- |
| Dependency vulnerabilities, Rust formatting, workspace Clippy (`--all-targets --features bench -- -D warnings`), and workspace unit/integration tests | `make check` | `ci.yml`: `check` (Ubuntu) |
| CLI, MCP, schema, boundary, and extension manifest contracts | `make check` (`scripts/check-contracts target/debug/recall --extensions`) | `ci.yml`: `check` (Ubuntu). Native macOS schedule checks run locally only. |
| Contributor issue assignment, commit sign-off, `Closes #<issue>`, and `## Test evidence` | `.githooks/prepare-commit-msg` adds sign-off. `.githooks/commit-msg` guards release subjects. Neither checks PR content or issue assignment. | `contribution-gate.yml`: `pull-request` (owners, members, and collaborators are exempt) |
| Website static build when `website/` changes | `pnpm -C website build` | `pages.yml`: `build` (main push or manual dispatch, not PRs) |
| Official extension version increases, unused release tags, locked builds, and manifest fields | `BASE_SHA=<base-sha> python3 scripts/extension-release check` | `extension-release.yml`: `check` (PRs that change `extensions/**`, this workflow, or `scripts/extension-release`) |
| Cross-target release binaries (`linux-x86_64`, `macos-x86_64`, `macos-aarch64`, `windows-x86_64`) and tag validation | `cargo build --release` builds the host target only. Tag validation runs in CI. | `release.yml`, with `build-binaries.yml` (tag push or manual dispatch); `extension-release.yml`: `verify` / `build` (extension tag push or manual dispatch with a tag) |

Not covered by any check:

- macOS sequential TCC folder-permission prompts on protected directories and launchd access to external-volume binary or log paths (#311).
- Real Windows execution of fake-Git timeout descendant cleanup and non-macOS schedule rejection (#312).
- Post-kill `wait` under uninterruptible kernel I/O, such as a hard-mounted NFS stall (#312).
- Later launchd intervals after the first kickstart, sleep/logout transitions, and moving the binary after schedule installation (#310).
- The semantic worker spawn path retaining its separate process group. The process-group unit check simulates the OS mechanism only (#310).
- Interactive TUI visual layout and browser rendering of shared HTML bundles.
- Native third-party CLI execution for individual sources outside local adapter acceptance (#426). CI runs fixture and CLI contract checks only.
- Legacy Mistral Vibe 2.x sessions imported into Vibe 3.x while the legacy directory stays on disk (#425), and legacy Vibe 2.x fork-versus-continuation counter ambiguity or retained deleted parent sessions (#430). Revisit if a user reports duplicate Vibe search results or legacy usage mismatches.

Human review owns intent, scope, product semantics, and compatibility decisions. Reviewers must also make sure that:

- Diagnostics identify the probed resource or directory.
- Recovery advice remains platform-neutral when callers cross platforms.
- Documentation matches all affected callers.
- Acceptance evidence binds each claim to exact artifact paths and PIDs (#313).

Required status checks: none enforced as of 2026-11-30. Repository ruleset `main` (15013655) blocks default-branch deletion only.
Ledger: Issues labeled `gate-miss` and `gate-false-block`.

## Boundaries

- Core owns index writes, sync, import, storage, and migrations. Extensions
  consume the stable CLI JSON/JSONL protocol, never `recall.db` or Rust internals.
  See `docs/extensions.md` for the boundary and protocol contract.
- Machine-output commands emit only the requested data on stdout; progress and
  warnings go to stderr. Published fields cannot be removed, renamed, or change
  meaning without a `protocol_version` bump. SQLite schema is not public API.
- Keep Rust internals `pub(crate)` unless a current in-repo caller needs wider
  visibility. The normal library entrypoints are `init()` and `run()`.
  `publish = false` stays: workspace packages ship as application binaries.
- The optional `bench` feature exposes `src/bench_api.rs` for benchmarks only.
  Add fixtures there instead of widening internals; use temporary directories
  and in-memory databases, never the user's index.
- The independent rx launcher lives at https://github.com/samzong/rx.
- `skills/recall/` is embedded in the core binary and installed by
  `recall skill install`; edits require rebuilding the binary.
- `.local/` is scratch, not an architecture source.

## Releases

- Setup and release commands are in `DEVELOPMENT.md` and `Makefile`; commit
  hooks live in `.githooks/` (`git config core.hooksPath .githooks`).
- Core uses cargo-release. The release owner chooses the version bump;
  `make release-patch` is a dry run, and `EXECUTE=1` bumps, commits, tags, and
  pushes. The git-cliff hook prepends the changelog; preserve existing entries.
- `.github/workflows/release.yml` owns tag validation and publication. Release
  artifacts must come from the same commit that passed the gate.
- Extensions release independently; version bumps declare release intent.
  See `extensions/AGENTS.md`. The generated
  `website/public/extensions/catalog.json` must not be hand-edited.
