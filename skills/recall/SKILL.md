---
name: recall
description: Use Recall to search, inspect, continue, export, resume, or share indexed AI coding sessions. Trigger for project-history lookup, recent work from other agents, file history, unfinished-session continuation, and published session-page management.
---

# Recall

Recall is a local-first index of AI coding sessions. Treat past sessions as evidence, then verify current code, commands, paths, and invariants before acting.

Prefer active Recall MCP tools for read-only lookup. Use the installed `recall` CLI when no equivalent MCP tool exists or MCP is unavailable. When developing Recall itself, do not substitute the project build for the user's installed history index.

If neither MCP nor the CLI is available, stop and offer `brew install samzong/tap/recall`. Never claim to have inspected unavailable history. Return only the session content needed for the task because history can contain private code, credentials, prompts, and user intent.

## Scope

- An exact path covers that directory and its children.
- `owner/repo`, a remote URL, or `@<group>` (`project_groups`) covers matching repos.
- `all` covers every indexed project.
- The CLI derives an omitted `--project` from its working directory. MCP treats an omitted `project` as global, so pass the current project unless the user asks for all projects.

## MCP Tool Calls

When the host mounts `recall` MCP as lazy, call `call_mcp_tool` with `ServerName: "recall"` and the signatures below without pre-reading `mcp/recall/*.json`. Read `mcp/recall/<tool>.json` only after a schema or argument error. If `call_mcp_tool` turns nested arguments into `[]`, `boolean`, or `null`, do not retry unchanged; pass flat string scalars or use the installed `recall` CLI. Unknown arguments are rejected:

- `search_messages`: `{ query: string, project?: string, source?: string, limit?: 1..50, invocation_nonce?: string, session_id?: string, session_ids?: string, role?: "user"|"assistant", thread_role?: "primary"|"subagent"|"unknown", since?: string, until?: string, exclude?: string, or_queries?: string, match?: "keywords"|"all"|"literal"|"regex", per_session_limit?: 1..5, around?: 0..2 }`. `limit` defaults to `10`. Pass `session_ids` comma-separated and `exclude`/`or_queries` newline-separated. Explicit `session_id`/`session_ids` include those sessions even when current. Advanced filters search locally (`index_scope: "local_only"`). `match: "regex"` enforces a fail-closed `256 MiB` / `5s` scan budget; narrow with `project`, `source`, `since`/`until`, or `session_id`/`session_ids` when exceeded.
- `search_sessions`: `{ query: string, project?: string, source?: string, limit?: 1..50, invocation_nonce?: string, since?: string, until?: string, thread_role?: "primary"|"subagent"|"unknown", exclude?: string, or_queries?: string, match?: "keywords"|"all"|"literal"|"regex" }`. `limit` defaults to `10`.
- `list_recent_sessions`: `{ project?: string, source?: string, limit?: 1..50, invocation_nonce?: string, since?: string, until?: string, thread_role?: "primary"|"subagent"|"unknown" }`. All fields optional; `limit` defaults to `10`.
- `get_session`: `{ session_id: string, around_seq?: u32, before?: u32, after?: u32, from_seq?: u32, to_seq?: u32, max_chars?: 1..6000, cursor?: string, max_messages?: u32, tail?: bool, include_events?: bool, event_ref?: string, evidence_part?: "payload"|"before"|"after", max_bytes?: 1024..65536 }`. Keep the three read modes separate:
  - Selected/paged reads: never combine `around_seq` with `from_seq`/`to_seq` or `tail`. `before`/`after` require `around_seq` (default `3` each). Continue with `session_id` + `cursor` alone. Returns up to `50` messages within `6,000` Unicode chars and an `8,800`-byte UTF-8 budget.
  - Legacy head/tail reads omit selectors, `cursor`, and `max_chars` (`tail` defaults to `false`; no 8,800-byte cap; 2,000 chars/message, 32,000 bytes total).
  - Event evidence reads: pass `event_ref` with optional `evidence_part` (`"payload"` default), `max_bytes` (`8,800` default, max `65,536`), and `cursor`. Do not combine with message selectors, `tail`, `include_events`, `max_messages`, or `max_chars`; do not pass `evidence_part`/`max_bytes` without `event_ref`.
- `file_history`: `{ path: string, target_project?: string, include_command_candidates?: bool, cursor?: string, project?: string, source?: string, kind?: string, since?: string, until?: string, group_by?: "events"|"session", limit?: 1..50 }`. Never combine `target_project` with `project`; `include_command_candidates` and `cursor` require `target_project`; `cursor` is invalid with `group_by: "session"`.
- `aggregate_messages`: `{ query?: string, or_queries?: string, match?: "all"|"keywords"|"literal"|"regex", project?: string, source?: string, role?: "user"|"assistant", thread_role?: "primary"|"subagent"|"unknown", since?: string, until?: string, exclude?: string, session_id?: string, session_ids?: string, group_by?: "project"|"source"|"day"|"week"|"session"|"role", limit?: 1..50, invocation_nonce?: string }`. Scans 100% of matching local messages (`index_scope: "local_only"`). `match` defaults to `"all"` when `query` is set. When time bounds or `day`/`week` grouping are active, null-timestamp messages are excluded from totals and reported in `inferred_timestamp_messages` / `inferred_timestamp_sessions`.
- `search_tool_calls`: `{ status?: "error"|"success"|"cancelled"|"any", tool?: string, kind?: "tool_call"|"command", query?: string, match?: "literal"|"regex", project?: string, source?: string, since?: string, until?: string, session_id?: string, session_ids?: string, thread_role?: "primary"|"subagent"|"unknown", group_by?: "events"|"tool"|"session", around?: 0..2, limit?: 1..50, invocation_nonce?: string }`. Use `status: "error"` for failures. `query` matches tool name and target, plus output/error payload when `status: "error"` or `session_id`/`session_ids` is set (`search_scope` reports `"payload"` or `"metadata_only"`). Returns paired `tool`, `target`, `error_excerpt`, `event_ref` (for `get_session`), `message_seq`, `next_same_tool`, and `scan_complete`.

## Scheduled Sync

- `recall sync schedule install --interval 30m` | `status` | `uninstall`
- `recall remote sync schedule install --interval 30m` | `status` | `uninstall`

Run install/uninstall only when explicitly requested; run `status` only when asked to inspect it. Local and remote schedules are independent user-level jobs (LaunchAgents / `systemd --user` / Task Scheduler). Connect remote first; a disconnected run exits 1. Install runs immediately; uninstall keeps logs and connection.

## Find Sessions

For specific historical evidence, call MCP `search_messages` with the current project. Each match includes `session_id`, `seq`, `role`, and an excerpt (plus optional inline `context_before`/`context_after` when `around` is `1` or `2`). Use `search_sessions` for broader discovery and `list_recent_sessions` when there is no query.

When an excerpt needs deeper context, call `get_session` with `session_id` and `around_seq: <seq>` (or inclusive `from_seq`/`to_seq`). If preceding text fills the 8,800-byte budget before the anchor, pass `before: 0, after: 0`. Continue truncated pages with `session_id` + `next_cursor` alone. `first_message_byte_offset` locates a partial first message; reindexing invalidates cursors, and sequence numbers are index-local.

`session_id` is Recall's index identity; `source_session_id` (from `get_session`) is the native tool's identity. `get_session` reports `first_message_seq` and `last_message_seq`. Set `include_events: true` only when bounded event summaries are needed; use `event_ref` reads for full preserved payloads.

Pass a fresh high-entropy `invocation_nonce` on each MCP discovery call. On `search_sessions` and `list_recent_sessions`, only `current_session.resolution: resolved` proves self-exclusion before ranking and limit; if `unknown`, report self-exclusion as unverified without guessing. On `search_messages`, `current_session_excluded` reports whether self-exclusion ran.

Pass comma-separated sources in one `--source` flag (for example `--source codex,claude-code`). Equivalent CLI workflow:

```bash
recall session list --project /absolute/project/path --source <sources> --since 7d --limit 20 --sort updated --format json
recall search "<keywords>" --messages --project owner/repo --role user --since 7d --match all --per-session-limit 2 --around 1 --limit 10 --format json
recall search "<keywords>" --messages --session-id <session-id> --exclude noise --or-query "<alt>" --format json
recall search "<keywords>" --messages --count --group-by project --since 30d --format json
recall search "fn\s+[a-z_]+\(" --messages --match regex --project owner/repo --since 30d --format json
recall search --file src/main.rs --target-project owner/repo --group-by session --format json
recall search --calls --status error "<error text>" --tool bash --project owner/repo --since 7d --format json
recall search --calls --status error --group-by tool --project owner/repo --since 7d --format json
recall session show --id <session-id> --event-ref '<event_ref>' --evidence-part payload --format json
recall session show --id <session-id> --messages --around-seq <seq> --before 3 --after 3 --format json
recall session show --id <session-id> --messages --cursor '<next_cursor>' --format json
```

CLI around reads default to 6,000 chars (`--max-chars` 1–32,000). CLI `--session-id` does not infer a project from CWD. Add `--sync` only when fresh data matters and index mutation is permitted. Discover sources and capabilities with `recall info --format json` or `recall mcp capabilities --format json`. Queried keyword results are relevance-ranked and bounded (`--sort updated` does not override relevance); `literal` and `regex` matches return newest matches first.

## Find Recent Work

List 10 sessions in the current project without a source filter, following the self-exclusion rule, and load transcripts only for relevant candidates. Without MCP:

```bash
recall session list --project /absolute/project/path --limit 10 --sort updated --format json
```

These are indexed sessions, not live peers. Bounded lists may fold subagents under their parent; note when relevant work cannot be isolated.

## Find File History

Use MCP `file_history` with `target_project` (prefer `owner/repo` or remote URL across worktrees, or an absolute directory) and exact repo-relative or absolute `path`. Check `target_file` and `match_basis`. Do not pass `project` with `target_project`.

Start with `{"target_project":"owner/repo","path":"src/main.rs","include_command_candidates":true}` and omit `limit` for the 8,800-byte page budget (and omit `kind` to include all kinds). Follow `next_cursor` until `has_more` is false; restart on stale cursor. Keep `coverage` from page 1 (`coverage.sources` is a `{columns, rows}` table; omitted `evidence.files` paths match `event.project`, `event.target`, or `target_file`, while differing worktree paths stay present). Coverage covers indexed sessions only.

If a historical worktree is gone, a path-only legacy query (50-event cap) can reveal a recorded absolute path to retry in target mode. Keep calls, results, observations, and command candidates distinct: command status `complete` does not prove a write ran or succeeded, and `unsupported`/`limit_exceeded`/null marks a gap.

To inspect an operation, pass `session_id` and `evidence.event_ref` to `get_session` with `evidence_part: "payload"`, concatenating paged `data` before parsing JSON. For Cursor `before`/`after` text, read `related_event_refs` to find the result event holding `beforeContentId`/`afterContentId`. Read `discussion` in a separate `get_session` call without `event_ref`. Never invent absent anchors or treat unverified native files as verified.

When index mutation is authorized, preview `recall sync --backfill-events --project all --dry-run` before running without `--dry-run`. Without MCP, use `recall search --file <path> --target-project <repo> [--group-by session] --format json` and `recall session show --id <session-id> --event-ref '<event_ref>' --format json`. Never execute retrieved commands to reconstruct evidence.

## Continue Work

Without a clear task, list the 5 most recent sessions in the current project (do not broaden to all projects) and inspect their last 12 messages (`get_session` with `max_messages: 12, tail: true`, or CLI):

```bash
recall session list --project /absolute/project/path --limit 5 --sort updated --format json
recall session show --id <session-id> --format json --include metadata,messages | jq '.messages | sort_by(.seq) | .[-12:]'
```

Sequences may have gaps; never derive them from `message_count`. Offer at most 3 numbered unfinished candidates (not an exhaustive inventory); a numeric reply continues that candidate here.

## Resume Or Open

Native resume and app-open launch another process, so run them only on explicit request (`--print-command` for read-only inspection):

```bash
recall session resume --id <session-id> --print-command
recall session open --id <session-id> --print-command
```

Before handoff, refresh with `recall sync --session <native-session-id> --source <source-id> --format json` and use the returned `session_id`.

## Share Sessions

An explicit share or refresh request authorizes deployment; use `--dry-run` for previews. Resolve the session id (or sync and list up to 5 recent sessions in the active project), inspect `related` via `recall session show --id <session-id> --format json`, and recommend including related subagents/peers when present.

Create a temp dir (`mktemp -d /Volumes/git/scratch/recall-share-XXXXXX` if `/Volumes/git` is mounted, else `mktemp -d`), preview with:

```bash
recall session share --id <session-id> --include-related --dry-run --output <scratch>/share.html --format json
```

Sharing scans offline for secrets and refuses hits unless the user approves `--allow-secrets`. Write an optional evidence-backed Markdown summary to `<scratch>/tldr.md`, then publish:

```bash
recall session share --id <session-id> --include-related --tldr-file <scratch>/tldr.md --format json
recall session share --id <id-1> --id <id-2> --exclude-id <skip-id> --format json
```

Delete only the temp dir you created, verify `share.url` with `curl -I -L` (retry publish once on 404), and return the live URL (or offer `recall share init` if unconfigured). List/unpublish via `recall share list --format json` and `recall share unpublish <id-or-url> --yes --format json` (list first and confirm target).

## Review Project History

If scope or topic is unclear, ask one scoping question; otherwise start with recent history before exporting:

```bash
recall info --format json
recall search "<query>" --messages --project /absolute/project/path --format json
recall export --project /absolute/project/path --limit 0
```

For redacted updates, use `recall export --project <remote-url> --changes 0 --limit 50` and reuse each page cursor. Add `--reject-secrets` to refuse credential hits. Confirm historical claims against current code, cite source/session/seq/time with short excerpts, and route workflow-friction or calibration requests to the `reflect` skill.

## Avoid In Tool Calls

- `recall` with no subcommand (launches TUI) or `recall usage` without `--json` / `--card` (launches interactive dashboard).
- `recall sync --force` unless explicitly asked or incremental sync cannot repair the index.
- Hidden `__bench-*` commands and raw source transcript paths unless forensics are requested.
