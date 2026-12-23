# Local checks and CI

Run `rustup toolchain install` at the repository root. Development, CI, and releases use `rust-toolchain.toml`.
The weekly and manual canary tests stable and beta. CI also compiles all targets with default and all features on Rust 1.98.0, the minimum in `Cargo.toml`.

## Install the tools

Use Python 3.11 or later for `tomllib`. Install cargo-deny 0.22.3, cargo-shear 1.14.1, typos 1.53.0, actionlint 1.7.12 and zizmor 1.33.1.
On macOS, install the tools with Homebrew.

```bash
brew install cargo-deny cargo-shear typos-cli actionlint zizmor
```

Homebrew installs the current versions. For the exact CI versions, see `.github/actions/quality-tools/action.yml` and `.github/workflows/ci.yml`.

## Run the checks

Before you push, run `make check`. It checks the lockfile, dependencies, formatting, docs, tests, builds, and contracts.
It runs Clippy on all targets with default and all features.
Every lint exception needs a reason. Limit unsafe code to native bindings and SQLite trace helpers.
Adapters and MCP handlers cannot use `print!` or `println!`. The MCP capabilities command prints its report.
Rustdoc covers all features and private items.
Make uses `--locked` where supported, `CARGO_BUILD_WARNINGS=deny`, and `RUSTDOCFLAGS=-Dwarnings`.

CI runs on pushes to `main`, pull requests, and calls from other workflows.
The `plan` job runs `scripts/ci-plan` to choose `fast` or `full` mode and to decide whether a pull request needs a release rehearsal.
Pull requests cancel older runs on the same pull request. Pushes to `main` and workflow calls do not cancel in-progress runs.
If a pull request changes only documentation, `website/`, or static asset files, `plan` selects `fast` mode.
For pushes to `main`, `plan` runs `full` mode when the diff cannot be resolved or changes dependency, toolchain, workflow, or release inputs (`Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `Makefile`, `scripts/ci-plan`, `scripts/run-tests`, `scripts/release-*`, `scripts/regenerate-changelog`, `.github/workflows/**`, `.github/actions/**`, or `.github/zizmor.yml`).
Ordinary `main` merges that already passed pull-request `merge-gate` run in `fast` mode so they do not re-queue macOS and Windows runners.
In `fast` mode, `governance` runs `typos` and makes sure that the `website/` entry files exist when `website/` changed. CI skips `linux`, `macos`, `windows`, `msrv`, and `rehearsal`.
Pull-request changes to `skills/`, `examples/`, `tests/`, `scripts/`, workflows, or Rust files always run in `full` mode.
In `full` mode, `governance` runs formatting, dependency, spelling, workflow, plan self-test, and documentation checks.
The `msrv` job reads the minimum Rust version from `Cargo.toml`.
The `linux` job runs both Clippy commands, the sharded library test runner (`scripts/run-tests --print-hash`), doctests, a workspace build, and the shared contracts.
The `macos` and `windows` jobs compile and run the sharded library test runner (`scripts/run-tests --print-hash`), a workspace build, and platform contracts with `RUSTFLAGS=-Dwarnings` and `CARGO_PROFILE_DEV_DEBUG=0`.
Each platform job logs the SHA256 hash of its library test binary.

Linux needs a systemd user manager. macOS tests FSEvents and launchd.
On Linux and macOS, the schedule test leaves an existing personal schedule in place.
It skips the lifecycle test locally and fails on GitHub Actions.
Windows runs Task Scheduler separately before the shared contracts.
Use a clean GitHub-hosted Windows runner because Recall uses Windows known folders even if you change `HOME`.
The fake Git timeout and extension service tests require POSIX.
The Git timeout contract sets `RECALL_GIT_PROBE_TIMEOUT_SECS=2` to test process-group cleanup and lock release without a 60-second wait. Production keeps the 60-second default.

The `merge-gate` job requires `plan` and `governance` to succeed on every run.
In `fast` mode, `merge-gate` makes sure that the skipped jobs stayed skipped and rejects reusable workflow calls and non-`main` pushes.
In `full` mode, `merge-gate` requires all five core jobs to succeed.
On pull requests to `main`, `plan` requires a five-platform rehearsal for `release/v*` branches and for changes to `Cargo.lock`, `rust-toolchain.toml`, release scripts, release workflows, or release-relevant sections of `Cargo.toml`.
Changes limited to `[profile.local]`, `[profile.dev]`, `[dev-dependencies]`, or `[lints]` in `Cargo.toml` skip the rehearsal.
The gate waits for the archive manifest when a rehearsal runs. Other pull requests skip the rehearsal.
The separate `pull-request` job runs the contribution rules from the trusted base commit.

The active repository ruleset `main` (15013655) prevents deletion of the default branch.
It requires both `merge-gate` and `pull-request` from the GitHub Actions app `15368`.
If `main` advances, update your pull request branch before you merge.
No one can bypass this ruleset.
For version changes, follow the [release procedure](../DEVELOPMENT.md#cut-a-release) to open a release PR.

Run `make audit` to review the locked dependencies. Cargo and cargo-shear both look for unused dependencies.
Keep the advisory exception list empty. Only `option-ext` 0.2.0 can use MPL-2.0 through `dirs-sys`. For each duplicate version, try a targeted Cargo update first.
If parent crates require incompatible versions, record the exact version and the reason in `deny.toml`.

## Review dependency updates

The Dependency report workflow runs each Monday. You can also run it from Actions.
Read the job summary or download the `dependency-report` artifact.
The report lists compatible direct and transitive updates and checks the current dependencies.
It does not change the lockfile or open a pull request.

## Check workflows and spelling

Run `typos` for spelling and `make workflows` for actionlint and offline zizmor checks.
The contribution gate needs issue comments for assignment and the trusted base commit for pull request checks.
The two trigger exceptions in `.github/zizmor.yml` apply only to those event declarations.
Keep local references in the `./` form until actionlint accepts the `$/` syntax that zizmor recommends.

Set `rust-analyzer.check.command` to `clippy` for the rules in `Cargo.toml`. `clippy.toml` permits `unwrap`, `expect`, and `panic!` in tests.
