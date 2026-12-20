# Adding a New Source Adapter

Recall discovers AI coding sessions through **source adapters**. A source adapter is
the single entry point for a tool. Search is the base capability; usage is an
optional extension on the same adapter.

Start with search. Add usage only when the tool exposes token data.

## 1. Add Search Support

Create `src/adapters/<tool>.rs`:

```rust
use crate::adapters::{
    AdapterSyncContext, RawMessage, RawSession, ResumeCommand, ScanSettings, SourceAdapter,
    SyncScanOutput,
};
use crate::types::Role;

pub(crate) struct MyToolAdapter;

impl SourceAdapter for MyToolAdapter {
    fn id(&self) -> &str { "my-tool" }       // stored in DB, used for filtering
    fn label(&self) -> &str { "MT" }          // short label shown in TUI

    fn resume_command(&self, _: &str) -> Option<ResumeCommand> { None }

    fn scan(&self, _: &AdapterSyncContext, _: ScanSettings) -> anyhow::Result<SyncScanOutput> {
        let data_dir = dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("no home dir"))?
            .join(".my-tool");
        if !data_dir.exists() {
            return Ok(SyncScanOutput::default());
        }

        let mut sessions = Vec::new();

        // Parse session files or databases here...
        // For each session found:
        sessions.push(RawSession::search_only(
            "unique-session-id",                         // tool's native session ID
            Some("/path/to/project".to_string()),
            1700000000000,                               // Unix timestamp in milliseconds
            None,
            None,
            vec![
                RawMessage {
                    role: Role::User,
                    content: "user message text".to_string(),
                    timestamp: None,
                },
                RawMessage {
                    role: Role::Assistant,
                    content: "assistant response text".to_string(),
                    timestamp: None,
                },
            ],
        ));

        Ok(SyncScanOutput::from_sessions(sessions))
    }
}
```

## 2. Register it

In `src/adapters/mod.rs`, add two lines:

```rust
pub(crate) mod my_tool;  // add module declaration
```

```rust
pub(crate) fn all_adapters() -> Vec<Box<dyn SourceAdapter>> {
    vec![
        Box::new(claude_code::ClaudeCodeAdapter),
        Box::new(opencode::OpenCodeAdapter),
        Box::new(codex::CodexAdapter),
        Box::new(my_tool::MyToolAdapter),  // add to registry
    ]
}
```

That's it. The DB schema, search engine, TUI source filter, and CLI `--source` flag all pick it up automatically.

## Search Contract

| Field | Type | Required | Notes |
|-------|------|----------|-------|
| `id()` | `&str` | yes | Lowercase, kebab-case. Stored in SQLite `sessions.source` column. |
| `label()` | `&str` | yes | 2-4 uppercase chars. Shown in TUI session list and filter bar. |
| `source_id` | `String` | yes | The tool's native session identifier. Must be unique per source. |
| `started_at` | `i64` | yes | Unix timestamp in **milliseconds**. |
| `messages` | `Vec<RawMessage>` | yes | Ordered by time. Only `User` and `Assistant` roles. |

## Optional: Add Usage Support

Usage is not a separate adapter. It is token data attached to the same
`RawSession`.

Add a parser version:

```rust
const USAGE_PARSER_VERSION: u32 = 1;

impl SourceAdapter for MyToolAdapter {
    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    // ...
}
```

Then attach usage events to the session:

```rust
let usage_events = vec![/* RawUsageEvent values parsed from the same tool data */];

sessions.push(
    RawSession::search_only(source_id, directory, started_at, updated_at, entrypoint, messages)
        .with_usage(usage_events, USAGE_PARSER_VERSION),
);
```

If the adapter uses file mtimes to skip unchanged sessions, pass the same parser
version into file scanning:

```rust
file_scan::run_file_scan_with_options(
    context,
    since_ts,
    file_scan::FileScanOptions {
        usage_parser_version: Some(USAGE_PARSER_VERSION),
        ..Default::default()
    },
    entries,
    parse_my_tool_session_for_entry,
)
```

This lets Recall backfill usage when the usage parser changes, even when the
session messages did not change.

Usage event rules:

| Field | Notes |
|-------|-------|
| `event_key` | Stable and unique within the session. |
| `model` / `provider` | Use source data. Use `unknown` only when the source does not record it. |
| token fields | Split into input, output, cache read, cache write, and reasoning tokens. |
| `token_source` | `Observed` for source-reported values, `Derived` for deltas from counters, `Estimated` only for estimates. |
| `parser_version` | Set to `USAGE_PARSER_VERSION`; bump it when usage parsing changes. |

## Guidelines

- If the tool is not installed, return `Ok(SyncScanOutput::default())`.
- Open external databases read-only (`SQLITE_OPEN_READ_ONLY`) to avoid locking the user's data.
- Extract only `text` content. Skip tool calls, images, and internal metadata.
- Use `tracing::warn!` for recoverable parse errors, skip the session, and continue.
- Do not add usage support until the source exposes real token data.
- Do not create a separate usage adapter for the same tool.

## Verify

```bash
make check
cargo run -- sync -v
make search Q="test --source mt"
cargo run -- usage --source my-tool
make run
```

Before push, run `make check`. Make sure that sync reports the session count and
the TUI filter includes `MT`. Run the usage command only if the adapter supports usage.

### Prime Agent acceptance

Use an isolated `HOME` and Prime Agent 0.10.5. Install Prime Agent
inside a temporary directory. Configure a BYOK provider in
`$HOME/.prime/agent/models.json`, with `apiKey` set to an environment variable
name. Run `prime-agent -p` on a disposable project and request a file read,
a shell command, and a file edit. Ask it to print `PRIME_RECALL_DONE` after completion.
Inspect the resulting file and session JSONL.

With the same `HOME`, run these commands from the Recall checkout:

```bash
target/debug/recall sync --source prime-agent --project all
target/debug/recall session list --source prime-agent --project all --format json
target/debug/recall search PRIME_RECALL_DONE --source prime-agent --project all
target/debug/recall session show --source prime-agent --source-id "$session_id" --include metadata,messages,usage,events --format json
target/debug/recall session export --source prime-agent --source-id "$session_id" --include metadata,messages,usage,events
target/debug/recall usage --source prime-agent --project all --json
target/debug/recall session resume --source prime-agent --source-id "$session_id" --print-command
```

Obtain `session_id` from the native session header. Make sure that Recall returns
the working directory, one user prompt, the assistant response, linked REPL tool
events, and the token counts recorded by Prime Agent. Hidden harness messages
must not appear as user prompts. Resume prints `prime-agent --resume <id>`.
REPL command summaries and file diffs remain in event attributes.

Directory discovery follows Prime Agent precedence: `PRIME_AGENT_SESSION_DIR`,
its legacy alias `PRIME_AGENT_CODING_AGENT_SESSION_DIR`, project
`.prime/agent/settings.json`, global `settings.json`, then the agent directory's
`sessions` folder. `PRIME_AGENT_CODING_AGENT_DIR` overrides the agent directory.
Relative paths resolve from the current working directory. Arbitrary locations
selected only with `--session-dir` need a matching environment override for Recall.
Delete only the temporary installation, project, and index after validation.
The real-session fixture in `tests/fixtures/prime-agent/` came from macOS arm64
Prime Agent 0.10.5 on 2026-11-30. Live UI layout and other platforms need separate validation.

### Cherry Studio acceptance

Verified with the unmodified Cherry Studio 2.2.6 macOS arm64 release and
Recall 1.0.0-rc.2 on 2026-11-30. The app used a custom Anthropic-compatible
provider, with no Cherry Studio account. Its Claude Agent read `acceptance.txt`,
ran `pwd` with Bash, and used Edit to change `CHERRY_STUDIO_ACCEPTANCE_ALPHA`
to `CHERRY_STUDIO_ACCEPTANCE_BETA`. The native transcript ID was
`ce44bd17-4750-410d-8c42-8a832c0c13f2`; the Cherry UI session ID was different.
An ordinary chat returned `CHERRY_STUDIO_PLAIN_CHAT_ONLY` and stayed outside
the adapter inventory.

For a repeatable check, use a temporary workspace and a separate Cherry Studio
user data directory. On macOS, `HOME` and Electron's `--user-data-dir` alone do
not isolate Electron's native home and log paths. Redirect `home`, `appData`,
`userData`, and logs before application initialization when automating the app.
Keep the release app outside `/Applications`. Configure a provider, enable it,
create a Claude Agent, and ask it to perform the file task above. Use an
ordinary chat for the second marker. Do not place credentials in the fixture.

Set `CHERRY_STUDIO_DATA_DIR` to that Cherry Studio user data directory. Set
`HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME`, and `XDG_STATE_HOME`
to temporary locations for Recall, then run:

```bash
recall sync --source cherry-studio --project all
recall session list --source cherry-studio --project all --format json
recall search CHERRY_STUDIO_ACCEPTANCE_BETA --source cherry-studio --project all --format json
recall session show --source cherry-studio --source-id <native-id> --include metadata,messages,usage,events --format json
recall session export --source cherry-studio --source-id <native-id> --include metadata,messages,usage,events --reject-secrets
recall usage --source cherry-studio --project all --json
recall search CHERRY_STUDIO_PLAIN_CHAT_ONLY --source cherry-studio --project all --format json
```

Expect one Agent session, Read/Bash/Edit events, the final marker, three
token-bearing usage events plus the initial zero-token provider error, and no
ordinary-chat search result. The recorded Agent totals were
5 fresh input, 389 output, 36,964 cache read, and 18,962 cache write tokens.
Repeated sync must retain these totals. The sanitized fixture preserves all
11 original user/assistant JSONL records and replaces only the workspace path;
SDK diagnostic and request-shape records and attribution identifiers are
omitted. Native resume, Linux, and Windows execution were not verified. Close the temporary app and remove
only the temporary data after checking the results.

### Gajae-code acceptance

Use an isolated `HOME` and gajae-code 0.22.3 (`gjc`). Install the package inside
a temporary directory. Configure a BYOK provider in `$HOME/.gjc/agent/models.json`.
Set `apiKeyEnv` to the name of an environment variable that contains the key.
From a disposable project, run `gjc -p --model <provider/model>` and request a file
read, a shell command, and a file edit. Ask it to print `GJC_RECALL_DONE`.
Inspect the edited file and the JSONL under `$HOME/.gjc/agent/sessions/`.
Version 0.22.3 uses `v2-` workspace directories. The session header records the
working directory and session ID.

With the same isolated `HOME`, repeat the Prime Agent commands above with
`--source gjc` and search for `GJC_RECALL_DONE`. Make sure that messages exclude
tool payloads, events retain linked tool calls and results, and usage matches
the recorded counts. Read paths come from result metadata. Patch edits retain
file evidence. Resume must print `gjc --resume <id>`. Run the native command
from the recorded working directory and ask it to recall the edit.

Directory discovery follows `GJC_CODING_AGENT_DIR`, its legacy alias
`PI_CODING_AGENT_DIR`, then `$HOME/.gjc/agent`. `GJC_CONFIG_DIR` or its legacy
alias `PI_CONFIG_DIR` changes the home-relative `.gjc` directory name. On macOS
and Linux, the default agent profile uses `$XDG_DATA_HOME/gjc/sessions` when
`$XDG_DATA_HOME/gjc` exists. Custom agent profiles use their own `sessions`
directory. Version 0.22.3 provides `--session-dir`, but no session-directory
environment variable or `settings.sessionDir` option. Recall discovers files
under the resolved session root. Arbitrary roots selected only by
`--session-dir` are not discovered.

The fixture in `tests/fixtures/gjc/` came from a real macOS arm64 session on
2026-11-30. Native resume returned the edited value. Delete only the temporary
installation, project, and index after validation. Other platforms and
interactive TUI layout need separate validation.

### Kimchi acceptance

Use an isolated `HOME` and Kimchi 1.43.2 from its official release archive.
Extract the archive into a temporary directory. Do not run the installer against the host.
Configure a custom provider in `$HOME/.config/kimchi/harness/models.json`.
Set `baseUrl` to the provider endpoint and `api` to `openai-completions`.
Set `apiKey` to `$VARIABLE_NAME`, with the dollar sign, and pass the key through that environment variable.
Keep `KIMCHI_API_KEY` unset for this custom provider. That variable selects Kimchi gateway authentication and model discovery.

From a disposable project, run `kimchi --no-auto-update --approve --yolo --provider <provider> --model <model> -p <prompt>`.
Request a file read, a shell command, and a file edit. Ask it to print `KIMCHI_RECALL_DONE`.
Use `--yolo` only in this isolated project. Inspect the edited file and the native session JSONL.

With the same isolated `HOME`, repeat the Prime Agent acceptance commands with
`--source kimchi` and search for `KIMCHI_RECALL_DONE`. Read the session ID from the native session header.
Make sure that Recall returns the working directory, timestamps, user and assistant messages, linked tool events, and recorded token counts.
Resume must print `kimchi --resume <id>`. Run the native command from the recorded working directory.
Ask it to recall the edited value without tools. Delete only the temporary installation, project, and Recall index after validation.

Version 1.43.2 writes sessions under `$HOME/.config/kimchi/harness/sessions/--<cwd>--/`.
Its entrypoint sets `KIMCHI_CODING_AGENT_DIR` and `PI_CODING_AGENT_DIR` to the home-based harness directory.
It ignores incoming values of those variables and `XDG_CONFIG_HOME` for session storage.
Recall follows that observed home-based path. The upstream README also describes project `.kimchi/sessions/` under its older Ferment section.
The normal print and resume runs did not create that directory. Recall does not scan that unverified project path.

The fixture in `tests/fixtures/kimchi/` came from a real macOS arm64 session on 2026-11-30.
It retains the session header, model selection, prompts, tool calls, results, and usage.
It omits system prompts and harness diagnostics. Project paths use `/tmp/kimchi-project`.
Native resume returned `KIMCHI_RECALL_INPUT=42`. Other platforms, interactive layout, and Ferment-specific storage remain unverified.

## CI

Run `rustup toolchain install` at the repository root. Development, CI, and releases use `rust-toolchain.toml`.
The weekly and manual canary tests stable and beta. CI also compiles all targets with default and all features on Rust 1.98.0, the minimum in `Cargo.toml`.

Before you push, run `make check` as Ubuntu CI does. It checks the lockfile, dependencies, formatting, docs, tests, builds, and contracts.
It runs Clippy on all targets with default and all features. Windows CI runs Clippy with all features.
Make uses `--locked` where supported, `CARGO_BUILD_WARNINGS=deny`, and `RUSTDOCFLAGS=-Dwarnings`.

Set `rust-analyzer.check.command` to `clippy` for the rules in `Cargo.toml`. `clippy.toml` permits `unwrap`, `expect`, and `panic!` in tests.

`build-cache.yml` warms the per-target release caches on a periodic schedule or by manual dispatch. Exact cache hits skip rebuilding the binaries, and tag-triggered release runs restore caches saved from `main`.

Regression and eval harness tests live in `src/integration/` inside the library crate. Run them with:

```bash
cargo test integration::regression
cargo test integration::eval_harness
```

The former standalone targets `cargo test --test regression` and `cargo test --test eval_harness` are no longer used.

## Benchmarks

Benchmarks run locally on demand. Timings depend on the machine and its current
load; use them for local investigation rather than a CI regression gate. No
benchmark results are uploaded to an external service.

`benches/recall.rs` is a single [divan](https://github.com/nvzqz/divan) target
grouped by pipeline stage:

| Group       | Covers                                                        |
| ----------- | ------------------------------------------------------------- |
| `parsing`   | Claude Code and Codex JSONL transcript parsing                |
| `indexing`  | session/message writes, including FTS5 index maintenance      |
| `search`    | FTS5 keyword search and JSONL export                          |
| `analytics` | usage dashboard aggregation and remote URL parse              |
| `rendering` | plain-text transcript and shareable HTML rendering            |

Benchmarks sit behind the `bench` feature, which exposes `recall::bench_api` —
the shim that lets the bench binary reach crate-private hot paths and build
deterministic fixtures. Nothing in it is compiled into the shipped binary, and
every fixture uses a temporary directory or an in-memory SQLite database, so
running benchmarks never touches your `recall.db`.

```bash
make bench
cargo bench --features bench --bench recall --no-run
```

Add a benchmark by extending `src/bench_api.rs` with the fixture (it can reach
any internal module) and wiring it into the matching group in
`benches/recall.rs`.

Compare release binaries at the CLI entrypoints with a disk-backed corpus:

```bash
python3 scripts/benchmark-short-search --before /path/to/before/recall --after /path/to/after/recall --sessions 10000 --messages 26 --output /path/to/results
```

The search comparison checks identical JSON output, wall time, and macOS peak
RSS. Each record includes the Recall PID. The OS file cache stays intact. Add `--source-db`
to compare a read-only snapshot of a private index instead of generated data.
Generated fixtures require a schema-25 baseline.
Temporary copies stay local and are removed after the run.

## Releases

Releases are driven by `cargo-release`, which bumps `Cargo.toml`, updates
`Cargo.lock`, commits, tags, and pushes in one step. The GitHub Actions
release workflow triggers on `v*` tag push and builds cross-platform
binaries.

Recall is not published to crates.io. `publish = false` in `Cargo.toml` is the
current application release boundary, not a package metadata bug.

### One-time setup

```bash
cargo install cargo-release
cargo install cargo-audit --locked --version 0.22.2
git config core.hooksPath .githooks   # enables repository commit hooks
```

The `.githooks/prepare-commit-msg` hook appends `Signed-off-by` to every
commit, so both hand-written and `cargo-release`-driven commits satisfy the
project's DCO convention. The `.githooks/commit-msg` hook rejects a core
version bump unless its subject is `chore(release): bump to v{{version}}`.

### Cut a release

```bash
make release-patch              # dry-run: shows what would happen
make release-patch EXECUTE=1    # apply: bump, commit, tag, push
```

`release-minor` and `release-major` work the same way. The tag name is
`v{{version}}` and the commit subject is `chore(release): bump to v{{version}}`.
Tag-triggered release runs enforce the same subject before publishing. Manual
dispatch remains available to rebuild or reattach assets for historical tags.

### First release after a stale baseline

If `Cargo.toml` is at `0.1.0` but tags `v0.1.1`..`v0.1.3` already exist (because
earlier releases were tagged without bumping `Cargo.toml`), a patch bump will
collide with `v0.1.1`. Skip to the next free version explicitly:

```bash
cargo release 0.1.4              # dry-run
cargo release 0.1.4 --execute    # apply
```
