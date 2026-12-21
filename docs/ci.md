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

CI runs the same checks on pushes to main, pull requests and calls from other workflows.
The `governance` job runs formatting, dependency, spelling, workflow and documentation checks.
The `msrv` job reads the minimum Rust version from `Cargo.toml`.
The `linux`, `macos` and `windows` jobs each run both Clippy commands, all workspace tests, a workspace build and the shared contracts.
Each job logs the SHA256 hash of its library test binary.

Linux needs a systemd user manager. macOS tests FSEvents and launchd.
On Linux and macOS, the schedule test leaves an existing personal schedule in place.
It skips the lifecycle test locally and fails on GitHub Actions.
Windows runs Task Scheduler separately before the shared contracts.
Use a clean GitHub-hosted Windows runner because Recall uses Windows known folders even if you change `HOME`.
The fake Git timeout and extension service tests require POSIX.

The `merge-gate` job requires all five CI jobs to succeed.
On PRs to `main`, `release-plan` compares the proposed merge with its base.
Changes to Cargo.toml, the Rust toolchain, release scripts or release workflows also require a five-platform rehearsal.
The gate waits for the archive manifest. Other PRs skip the rehearsal.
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
