# Recall

Rust CLI/TUI for indexing and searching local AI coding sessions.
Data flow: adapters -> sync -> SQLite -> search -> CLI/TUI.

Read the nested `AGENTS.md` before changing `src/adapters/`, `src/db/`,
or `src/tui/`.
`CLAUDE.md` links to this file; edit this file once.

## Contributing

Routine contributor rules exempt repository owners, members, and collaborators.
Everyone else, including agents acting for a contributor, follows those routine rules.
Breaking-change rules apply to every author, including owners and agents.
`.github/workflows/contribution-gate.yml` runs on every pull request.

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

### Breaking changes

A breaking change is any incompatible change to a public Recall contract after `1.0.0`.
Breaking changes require a `MAJOR` version bump under SemVer 2.0.0.
Treat a change as breaking when it alters any surface below:

- Removing or renaming a CLI subcommand or flag, changing exit code semantics, or changing default command behavior.
- Removing, renaming, or changing the meaning of a published stdout JSON or JSONL field.
- Removing or renaming an MCP tool, removing a tool input field, or adding a required tool input field.
- Breaking an extension protocol, a remote synchronization object format, or a documented `config.json` key.
- Dropping automatic lossless SQLite upgrades from an earlier `1.x` schema version.

MCP tool responses serve agents, not extensions.
A change to MCP response fields is not a breaking change, and ships in a minor `-rc.N` release first.

For extension updates, `install` selects the source and `upgrade` preserves it.
Recall 1.2.0 treats enforcement of this rule as a compatible fix.
Leave installations without a recorded source unchanged until the user runs `install` again.

Before opening a breaking pull request, follow these rules:

- Open or reference a GitHub issue created before the pull request to discuss the incompatibility and migration path.
- Obtain explicit approval from the repository owner before implementing or merging a breaking change.
- Mark the Conventional Commit subject with `!` and add a `## Breaking changes` section to the pull request description.
- Wait for the repository owner to apply the `breaking-change-approved` label.
- Agents must never create or apply the `breaking-change-approved` label and must never merge a breaking pull request.

## Build and verify

- Before you push, run `make check`. CI splits these checks across jobs.
  Install the tools in the [CI guide](docs/ci.md).
  Keep `Cargo.lock` unchanged during checks. Reject RustSec exceptions.
  If you change a dependency, review the license and version rules in `deny.toml`.
- `make build` builds core. `cargo test <filter>` runs focused core tests.
- Core integration tests belong in `src/integration/`, enabled by `src/lib.rs`;
  `tests/fixtures/` holds data. Do not add root `tests/*.rs` targets.
  Other workspace crates keep their own test layouts.

## Merge gate

The `merge-gate` skill maintains this contract. Green checks cover the properties below. Human review covers the remaining decisions.

| Property | Local | CI |
| --- | --- | --- |
| Lockfile consistency, Rust formatting and rustdoc warnings for all features and private items | `make check` | `ci.yml` runs `governance` on Ubuntu |
| RustSec advisories, yanked crates, sources, licenses, duplicate versions, wildcards and unused dependencies | `make audit` | `governance` |
| Spelling outside historical fixtures and the frozen CLI contract, workflow syntax and static security rules | `typos` and `make workflows` | `governance` |
| Clippy on all targets with default and all features on Linux, plus library tests, doctests, and workspace builds on all three platforms | `make lint`, `make test`, `cargo build --locked --workspace` | `linux` runs both Clippy passes, library tests (`--lib`), workspace doctests, and builds. `macos` and `windows` run library tests (`--lib`) and workspace builds with `-Dwarnings`. |
| Minimum Rust version with default and all features | Use the Rust version in `Cargo.toml` | `msrv` on Ubuntu |
| Historical adapter fixtures, database migrations, usage ownership and parser-to-export round trips | `make test` | All three platforms log the SHA256 hash of the library test binary. |
| CLI, MCP, schema, boundary and 1.0 surface contracts | `python3 scripts/check-contracts target/debug/recall` on Linux and macOS | `linux` runs systemd user checks. `macos` runs FSEvents and launchd checks. `windows` runs Task Scheduler and the shared contracts on a clean hosted runner. |
| Fast lane for documentation/website PRs and already-gated non-release `main` merges, plus all five core CI jobs and any required release rehearsal | `python3 scripts/ci-plan --self-test` | `plan` routes docs/website-only PRs and non-dependency/non-release `main` pushes to `governance`. Code PRs and dependency, toolchain, workflow, or release `main` pushes require all five core jobs. |
| Breaking-change approval, contributor issue assignment, commit sign-off, `Closes #<issue>`, and `## Test evidence` | `.githooks/prepare-commit-msg` adds sign-off. `.githooks/commit-msg` guards release subjects. Neither reads pull request content or labels. | `contribution-gate.yml`: `pull-request` (enforces breaking-change rules for every author, plus contributor rules for non-maintainers) |
| Cross-target release binaries (`linux-x86_64`, `linux-aarch64`, `macos-x86_64`, `macos-aarch64`, `windows-x86_64`), upgrade smoke, and tag validation | `cargo build --release` builds the host target only. Run `python3 scripts/release-smoke local target/release/recall` before tagging. | `release.yml`, with `build-binaries.yml` (runs `scripts/release-smoke archive`, cross-version index upgrade checks, non-empty `CHANGELOG.md` checks, and tag validation) |

Not covered by any check:

- macOS sequential TCC folder-permission prompts on protected directories and launchd access to external-volume binary or log paths (#311).
- Real Windows execution of fake-Git timeout descendant cleanup (#312).
- Post-kill `wait` under uninterruptible kernel I/O, such as a hard-mounted NFS stall (#312).
- Later launchd intervals after the first kickstart, sleep/logout transitions, and moving the binary after schedule installation (#310).
- Later Linux `systemd --user` timer intervals after the first run, logout transitions with or without `loginctl enable-linger`, and moving the binary after schedule installation (#502).
- Non-administrator Windows desktop `InteractiveToken` schedule execution, visual suppression of console flashes under Windows Terminal, and later Task Scheduler repetitions after the first trigger (#503).
- Interactive TUI visual layout and browser rendering of shared HTML bundles.
- Native third-party CLI execution for individual sources outside local adapter acceptance (#426). CI runs fixture and CLI contract checks only.
- Legacy Mistral Vibe 2.x sessions imported into Vibe 3.x while the legacy directory stays on disk (#425), and legacy Vibe 2.x fork-versus-continuation counter ambiguity or retained deleted parent sessions (#430). Revisit if a user reports duplicate Vibe search results or legacy usage mismatches.

Review the two trusted triggers in `contribution-gate.yml` when you change the workflow.
Keep both jobs on the trusted event commit. Never run code from a pull request in these jobs.

Human review owns intent, scope, product semantics, and compatibility decisions. Reviewers must also make sure that:

- Diagnostics identify the probed resource or directory.
- Recovery advice remains platform-neutral when callers cross platforms.
- Documentation matches all affected callers.
- Acceptance evidence binds each claim to exact artifact paths and PIDs (#313).

As of 2026-12-21, the active repository ruleset `main` (15013655) protects the default branch from deletion.
It requires both `merge-gate` and `pull-request` from the GitHub Actions app `15368`.
The pull request branch must be up to date with the default branch before merge.
No one can bypass this ruleset.

Ledger: Issues labeled `gate-miss` and `gate-false-block`.

## Boundaries

- Core owns index writes, sync, import, storage, and migrations. Extensions
  consume the stable CLI JSON/JSONL protocol, never `recall.db` or Rust internals.
  See `docs/extensions.md` for the boundary and protocol contract.
- Machine-output commands emit only the requested data on stdout; progress and
  warnings go to stderr. Published fields cannot be removed, renamed, or change
  meaning without a `protocol_version` bump. SQLite schema is not public API.
- `scripts/contract_v1_surface.json` locks the `1.0` CLI and `config.json` surface for additive compatibility.
- Keep Rust internals `pub(crate)` unless a current in-repo caller needs wider
  visibility. The normal library entrypoints are `init()` and `run()`.
  `publish = false` stays: workspace packages ship as application binaries.
- The optional `bench` feature exposes `src/bench_api.rs` for benchmarks only.
  Add fixtures there instead of widening internals; use temporary directories
  and in-memory databases, never the user's index.
- The independent rx launcher lives at https://github.com/samzong/rx.
- `skills/recall/` is embedded in the core binary and installed by
  `recall skill install`; edits require rebuilding the binary.
- `docs/recall-overview/` is an external briefing snapshot, not per-PR live
  documentation. Routine feature, fix, and adapter pull requests do not need to
  update it. Refresh it before talks, investor briefings, or minor and major
  releases by inspecting `git log <recall-snapshot-commit>..HEAD --stat`, where
  `recall-snapshot-commit` is recorded in `docs/recall-overview/index.html`.
- `.local/` is scratch, not an architecture source.

## Releases

- Setup and release commands are in `DEVELOPMENT.md` and `Makefile`; commit
  hooks live in `.githooks/` (`git config core.hooksPath .githooks`).
- Start with a clean checkout at the tip of `origin/main`. The release owner chooses the version.
  Preview with `make release-patch`, `make release-rc` or `make release-version VERSION=1.3.0-rc.1`.
  Add `EXECUTE=1` to create the local `release/v<version>` branch and signed-off commit.
  Preserve previous changelog entries. Open a PR to `main` with the title `chore(release): bump to v<version>`.
  After CI, independent review and the five-platform PR rehearsal pass, use `land` to squash the PR with that title.
  GitHub can append the PR number.
- Wait for all five CI jobs and `merge-gate` on the exact merge SHA.
  Preview with `make release-tag VERSION=<version> SHA=<merge_sha>`.
  After all pre-release checks pass, add `EXECUTE=1` to create and push only the annotated tag.
- Compatible fixes and new adapters can ship as `1.x.y` after pre-release checks pass.
- If a release changes `SCHEMA_VERSION`, remote synchronization object formats, `config.json` structure, extension protocols, MCP response shapes, or release workflows, publish `-rc.N` first.
- Promote a tested `-rc.N` candidate to `1.x.y` without functional changes.
- Before tagging, run `make check` and `python3 scripts/release-smoke local target/release/recall` in an isolated scratch directory.
- Do not run an unreleased binary against the live user `recall.db`.
- Before tagging, make sure that `CHANGELOG.md` contains a non-empty section for the target version.
- `.github/workflows/release.yml` owns tag validation, cross-target `scripts/release-smoke archive` execution, cross-version upgrade checks, and publication.
- Release artifacts must come from the same commit that passed the gate.
- Wait for `rehearsal / verify` in the release PR before merging. All five hosts must run the archive and upgrade an index.
  Both Linux targets must build and run in separate AlmaLinux 8 containers with glibc 2.28.
- After tagging, make sure that `release.yml` tests, builds and publishes the same commit.
  Download all five archives and `SHA256SUMS` into one directory.
  For each file, run `gh attestation verify <file> --repo recall-org/Recall` with the file name.
  Run `shasum -a 256 -c SHA256SUMS` or `sha256sum -c SHA256SUMS`.
- For prereleases, make sure that GitHub marks the release `Pre-release` without moving `Latest` or `samzong/homebrew-tap`.
- For stable releases, make sure that GitHub updates `Latest` and `samzong/homebrew-tap`, then run `python3 scripts/check-contracts` on a downloaded release binary.
- Run the `merge-gate` scan before the next release cycle to audit post-release defects.
- Official extensions release independently in `recall-org/recall-<name>`.
  The [recall-org/extensions](https://github.com/recall-org/extensions) repository
  owns the registry and `recall-probe` reference implementation.
  The official catalog is https://recall-org.github.io/extensions/catalog.json.
