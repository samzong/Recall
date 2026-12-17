# Recall Extensions Design

Status: Implemented design for Recall 1.0.0-rc.3 and CLI protocol 2.

## Goal

Keep Recall core small and stable: a local session index plus a stable query
surface. As product features grow, workflow, report, publish, and UI surfaces
should evolve as optional, independently shippable official extensions.

## Problem

Recall's core data flow is:

```text
source adapters -> sync -> SQLite -> search -> CLI/TUI
```

Feature pressure will keep building around that core: sharing, reflection,
dashboards, search UIs, token/scale analytics, and agent-facing workflows. Each
feature can be reasonable on its own, but merging all of them into core grows
the binary, CLI surface, TUI surface, and test matrix.

Without an explicit boundary, core bloats one reasonable feature at a time.

## Decision

1. Core is the data plane plus a stable query protocol.
2. Extensions are external executables that consume that protocol.
3. The extension model is Cargo/Git-style external subcommands.
4. Managed extension binaries are named `recall-<name>`; `recall <name>`
   dispatches to installed official extensions.
5. The stable contract is CLI JSON/JSONL output, not Rust API and not SQLite
   schema.
6. Reject Rust dylib plugins, in-process plugin API, and a WASM runtime for now.
   Revisit WASM only if running untrusted third-party code becomes a real
   requirement.

## Boundary

The criterion is not "read-only". The sharper boundary is:

- Capabilities that write the Recall index, data plane, or schema migrations
  belong in core.
- Capabilities that do not mutate the Recall index/data plane/schema and only
  consume the stable query protocol are extension candidates.
- Extensions may write their own local artifacts, config, or external provider
  resources after explicit user action, but they should not write the Recall
  SQLite index directly.

Core owns:

- source adapters, sync, import, storage, and schema migrations;
- full-text search;
- session identity and repo/project resolution;
- the extension host: official catalog discovery, managed install, dispatch,
  list, remove, and upgrade;
- bundled Agent Skill install.

Extensions own:

- workflow, report, and calibration products;
- provider-specific publishing;
- web UI dashboards and search surfaces;
- token/scale analytics views beyond the built-in usage report;
- agent-facing discussion, proposal, and calibration loops.

Usage tracking stays in core. Token events are data-plane records written by
source adapters during sync.

Remote storage providers use the [remote synchronization
contract](remote-sync.md). Core invokes a managed `recall-<provider>` process
for object transport; the provider never merges sessions or accesses the
index.

Skills and extensions are different:

- bundled skills (`recall skill install`) are agent-facing prompt bundles;
- extensions are executables;
- one feature can ship both a skill and an extension.

## Why External Subcommands

Rust CLI extension options:

| Approach | Verdict |
| --- | --- |
| External subcommand binaries (`cargo-*`, `git-*`, `gh` extensions) | Chosen. No ABI risk, language-agnostic, and proven in long-lived tools. Cargo also recommends integrating through the CLI instead of linking Cargo as a library. |
| Long-lived protocol subprocesses (Nushell plugins, Terraform providers) | Worth it only when plugins join the host's inner loop. Recall extensions are command-shaped for now. |
| WASM sandbox (Zellij, Extism) | Solves untrusted-code execution. Recall's current problem is product boundary and optional feature distribution, not sandboxing. |
| Rust dylib (`libloading`, `abi_stable`) | Rust has no stable ABI. `unsafe extern "C"` boundaries and per-platform symbol issues are permanent maintenance debt. |
| Cargo features | Compile-time trimming, not user-installable extensions. Orthogonal to this model. |

References:
[Cargo external tools](https://doc.rust-lang.org/cargo/reference/external-tools.html),
[gh extensions](https://cli.github.com/manual/gh_extension),
[Extism plug-in system](https://extism.org/docs/concepts/plug-in-system/),
[Rust linkage](https://doc.rust-lang.org/reference/linkage.html),
[libloading](https://docs.rs/libloading/latest/libloading/).

## Protocol Contract

Extensions consume Recall through the CLI:

```bash
recall info --format json
recall session list --project all --format json
recall session list --project /repo --format json
recall session list --query "query" --project /repo --format json
recall search "query" --project /repo --format json
recall session show --id <id> --format json --include metadata,messages,usage,events
recall export --project /repo --include metadata,messages,usage,events
```

Core query surface in CLI protocol 2:

- `recall info --format json` exposes `protocol_version`, database schema
  version, and export record schema version;
- `recall session list` supports `--format json|jsonl`;
- `recall search --format json` is a thin wrapper over the same JSON shape as
  `recall session list --query ... --format json`;
- `recall search --messages --format json` returns individual FTS matches in
  `matches`, with session identity, message sequence, role, and a match-centered
  excerpt; the default session-search shape is unchanged.
- `recall session show` supports `--format json|jsonl`;
- `recall export` emits JSONL, one session record per line, with export record
  schema version 7, and supports `--include metadata,messages,usage,events`
  for field projection. Export projections must include `messages` unless
  `--messages none` is set; `usage` and `events` are optional add-ons.
  Only `usage-ownership` adds `usage_events[].is_counted`.
  Defaults and `--include all` omit this field.
  `recall session list` and `recall export`
  also accept `--thread-role primary|subagent|unknown` to filter by topology;
- [`recall export --changes`](export.md) emits conversation changes with stable IDs,
  copy IDs, revisions and removal records. It uses a separate cursor and record format.
- Paged `session show` reads (`--around-seq`, `--max-chars`, or `--cursor`)
  add `truncated`, `next_cursor`, and `first_message_byte_offset`. Message
  content may be a fragment; consume all cursor pages before treating it as
  a complete transcript. Do not import a partial page as a complete session.
  Cursors expire when the session is reindexed.
- `recall session show --format json` defaults to metadata only. Extensions
  that need transcript data must pass `--messages` or
  `--include metadata,messages,usage,events`.
- `recall session show --format json` and `recall session list --format json`
  include `is_import` and `native_bound` on each session object. `native_bound`
  is `true` only when the local index holds a confirmed local native binding on
  the current host. It does not prove that the native file still exists on disk
  before the next sync. Team fallback records keep `is_import` set to `true` and
  set `native_bound` to `false`. `recall export` keeps schema v7 records
  unchanged and omits `is_import` and `native_bound`.
- `recall session forget` removes selected sessions from the local index and
  records local native (`ignored_native_sessions`) and/or remote sync
  (`ignored_sync_ids`) tombstones so local sync, single-session sync, import,
  and remote pull do not re-add them. Use `--list --format json` to inspect
  forgotten entries.
- `recall session unforget` removes forgotten tombstones by `--source` +
  `--source-id` and/or `--sync-id`. Pass `--restore-from <jsonl>` to perform a
  controlled native-first restore that falls back to an index-only restore
  while preserving the original session id, sync identities, and local-only
  team retraction state.
- `recall session delete [args...]` and `recall session trash [args...]` forward
  directly to the managed `recall-delete` extension (`delete` / `trash`) and
  unconditionally set `RECALL_BIN` to the active `recall` executable. When the
  `delete` extension is not installed, `--help` prints install guidance and
  exits `0`, while execution requests exit non-zero with
  `recall ext install delete` guidance.
- every session record carries `session.topology` (`thread_role` plus portable
  `parents[]`). Schema v7 event records retain `files` and nullable
  `command_evidence_status`, alongside `tool_call_id`, `is_meta`, and
  `visibility`. Import accepts schema v2 through v7; absent evidence fields in
  older records default to empty files or null, which means unknown coverage.
  These additions do not change `protocol_version`.

`protocol_version` is `2`. Without `--project`, commands resolve scope from
the current directory. For global results, extensions must pass `--project all` because
the caller's working directory would otherwise narrow the result set.
`--project` also accepts a repository identity (`owner/repo` or a remote URL).
Structured responses carry `filters.effective_scope`. For a full sync, pass
`recall sync --project all`.

See [Scope and export selection](extension-scope.md) for core-owned scope,
multi-source filters, usage deduplication, and exports without message bodies.

### Stability Rules

Stable protocol means machine output on stdout:

- stdout contains only the requested JSON/JSONL data;
- progress, warnings, sync status, and deploy status go to stderr;
- JSON objects may add fields;
- published fields must not be silently removed, renamed, or changed in meaning;
- breaking changes must bump `protocol_version`;
- each JSONL line must be one complete JSON object;
- pretty formatting is not the stable contract, field semantics are;
- non-zero exit code means failure.

Error output remains human-readable stderr until an extension needs structured
error handling. When that happens, add a machine-readable error envelope instead
of letting each command invent its own shape:

```json
{
  "error": {
    "code": "session_not_found",
    "message": "session not found: <id>"
  }
}
```

### Explicitly Unstable

- SQLite schema is unstable. Third parties cannot be prevented from reading the
  database file, but doing so is unsupported and may break in any release.
- Rust internals are unstable. Modules stay `pub(crate)`, `publish = false`
  stays intentional, and Recall does not expose a `recall-core` library crate.

### High-Frequency Consumers

High-frequency consumers such as live search web UIs pay a process-spawn cost
per query. If that cost becomes a bottleneck, core can add a long-lived serve
mode that speaks the same JSON protocol.

A long-lived serve mode is outside the current extension contract.

## Extension Model

- Naming: an extension binary is `recall-<name>`.
- Dispatch: `recall <name> [args...]` executes `recall-<name> [args...]` when
  `<name>` is not a core subcommand.
- Host command: `recall extension ...`, with `recall ext ...` as the short
  alias.
- Host surface: `recall ext list`, `recall ext install`, `recall ext remove`,
  and `recall ext upgrade`.
- Recall manages only official extensions from the official catalog. Local
  package installation and catalog overrides are not supported.

## Manifest

Managed install validates extension metadata. Each extension must support:

```bash
recall-<name> --recall-extension-manifest
```

stdout returns JSON:

```json
{
  "name": "probe",
  "version": "0.1.2",
  "protocol": 2,
  "min_recall": "0.4.0",
  "commands": ["probe"]
}
```

Manifest fields are identity and compatibility metadata. Descriptions are
catalog display metadata, not manifest contract.
The example uses the current `recall-probe` package. Its package version is
independent of the core version and CLI protocol.
The command name is the extension name: `recall probe` dispatches to
`recall-probe`.
Remote providers declare `"transport_version": 1`, independently of CLI
`protocol`. Non-provider extensions can omit it. If a provider lacks this field,
core rejects remote use and names the upgrade command. For R2 versions before
0.1.2, run `recall ext upgrade r2`. This preserves the provider configuration.
Core checks provider manifests on connect and sync. See
[transport details](remote-transport.md).

Providers must come from the official Recall extension catalog.
`recall ext install` and `recall ext upgrade` verify catalog SHA-256 values and
record the version in `installed.json`. Remote use requires a matching record
and manifest version, provider name, CLI protocol, `min_recall`, and transport
version. Schema-1 records without descriptions remain valid. Manual binary
copies are unsupported.

Tests of unpublished providers can seed an isolated HOME with fixture records
and a local binary. Users install after catalog publication. A core allowlist
couples providers to core releases and still accepts copies with matching names. Catalog records define availability, not a sandbox or tamper defense.
Each transport version increase must raise `min_recall` to the first supporting
core release because catalog selection uses this minimum.
Some extensions, including `recall-probe` 0.1.2, return a legacy `commands`
field for older hosts. Core ignores this field. It is not part of the current
manifest contract.

Do not add `capabilities` or `permissions` fields for native binaries. Recall
cannot enforce them, so they would be security theater. Permission semantics
only become meaningful in a sandboxed runtime such as WASM.

## Official Extension Distribution

Official extensions live in separate repositories:

| Extension | Repository |
| --- | --- |
| `probe` reference implementation and registry | [recall-org/extensions](https://github.com/recall-org/extensions) |
| `reflect` | [recall-org/recall-reflect](https://github.com/recall-org/recall-reflect) |
| `powercontext` | [recall-org/recall-powercontext](https://github.com/recall-org/recall-powercontext) |
| `r2` | [recall-org/recall-r2](https://github.com/recall-org/recall-r2) |
| `publish` | [recall-org/recall-publish](https://github.com/recall-org/recall-publish) |
| `opendal` | [recall-org/recall-opendal](https://github.com/recall-org/recall-opendal) |
| `calibrate` | [recall-org/recall-calibrate](https://github.com/recall-org/recall-calibrate) |

Core owns the extension host and stable CLI protocol. Each extension owns its
package version, tests, and releases. `recall-probe` supplies the minimal
reference package for manifest output, managed installation, and dispatch.

### Versioning

Core uses `v<version>` tags in `samzong/Recall`. Standalone business extensions
use `v<version>` tags in their own repositories. `recall-probe` uses
`recall-probe-v<version>` tags in `recall-org/extensions`.

Extension releases do not require a core release unless they need a new core
protocol. A package version change alone does not publish a standalone release.
Follow the release procedure in the extension repository.

Historical `recall-*-v*` tags and release assets remain in `samzong/Recall`.
Existing catalog entries retain their original download URLs and checksums.

### Current Binary Releases

See [extension distribution](extensions/distribution.md#current-binary-releases).

### Catalog

See [extension distribution](extensions/distribution.md#catalog).

### Managed Install Root

See [extension distribution](extensions/distribution.md#managed-install-root).

### Install, Upgrade, Remove

See [extension distribution](extensions/distribution.md#install-upgrade-remove).

### Third-Party Extensions

Third-party extension execution is not part of the current managed install
surface. Third-party code can still use Recall's stable CLI protocol directly,
but Recall does not install, list, or dispatch third-party extensions.

Do not add an open registry yet. The official catalog supplies managed extension
binaries. Third-party distribution can be designed later if there is real
demand.

## File History Compatibility Requirements

`file_history.target_project` selects a target file across session projects;
it cannot be combined with the older session-scope `project` parameter.
Existing path matching and head/tail or message-cursor reads keep their meanings
when the new selectors are absent. `get_session` evidence mode requires an
explicit `event_ref` and reads discussion separately.

Extensions obtain complete event records through CLI export or session detail
with `--include metadata,messages,events`. Preserve native payloads, file
associations, visibility, and command scan status through export/import. A
command candidate or `complete` scan status does not prove an operation ran or
succeeded. Event rows and Git commits are not independent edit counts.

MCP evidence pages are fragments, not export records; do not import a page as a
complete session. Imported source locators do not authorize native filesystem
reads. Missing source data and absent fields remain unknown. Schema migrations
and event backfill belong to core; extensions do not read SQLite or resolve
imported paths themselves.

## Non-Goals

- Rust dylib plugins;
- in-process plugin API;
- WASM runtime;
- plugin marketplace;
- a published `recall-core` library crate.
