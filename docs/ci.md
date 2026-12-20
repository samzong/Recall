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

Before you push, run `make check` as Ubuntu CI does. It checks the lockfile, dependencies, formatting, docs, tests, builds, and contracts.
It runs Clippy on all targets with default and all features. Windows CI runs Clippy with all features.
Make uses `--locked` where supported, `CARGO_BUILD_WARNINGS=deny`, and `RUSTDOCFLAGS=-Dwarnings`.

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

`build-cache.yml` warms the per-target release caches on a periodic schedule or by manual dispatch. Exact cache hits skip the scheduled build. Release jobs build without these caches.
