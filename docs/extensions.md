# Recall extension design

A Recall extension is an executable named `recall-<name>`. Write it in any language
that can run the Recall CLI and read JSON. An app that calls the CLI directly
needs no installation as an extension.

Use the [distribution guide](extensions/distribution.md) to install a catalog
release or a local archive, update it, or remove it. For incremental reads,
see [Import Recall conversations into your app](export.md).

## Boundary

Core owns source adapters, sync, import, the local index and its migrations.
Core resolves session identities and project scope, indexes usage and events,
and runs searches. Extensions must use the CLI to read or change the index.
Direct access to `recall.db` and Rust internals falls outside the public contract.

An extension can generate a report, display a dashboard or publish data with
the user's consent. It owns its configuration, output and release cycle.
For example, a report can group usage by model while Core decides which
usage events count. A bundled skill (`recall skill install`) supplies instructions
for an agent. It does not install an executable.

An extension can contact a server to answer a query. A query must never
start a service, scan sources in the background or upload local sessions.
This rule also applies when the query returns no results or the service
is stopped. Users control automatic sync through [`recall services`](#extension-services).

## How Core runs extensions

Built-in commands take precedence. For an external command, Core looks up the
extension by name in the [managed directory](extensions/distribution.md#managed-install-root).
Core never searches `PATH` for an extension. Installing a package does not
register new routes inside built-in commands. If you installed an extension
named `services`, use `recall -- services` followed by its arguments.
This also works for local archives. Use a different name for new packages.

| Entry point | What Core runs | Who controls the call |
| --- | --- | --- |
| `recall probe --help` | `recall-probe --help` | The caller supplies the arguments after the extension name. |
| `recall session delete` or `recall session trash` | `recall-delete delete` or `recall-delete trash`, then the remaining arguments | Core maps each built-in command to a subcommand of the installed `delete` extension. |
| `recall remote connect` and remote sync | A storage provider such as `recall-r2` or `recall-opendal` | Core configures the provider and requests object operations. |
| A session query with Team installed | `recall-team --recall-team-query` | Core can request Team results alongside local results. |

For external commands, Core sets `RECALL_BIN` to its own executable unless the
caller already set it. For both `session` commands that forward to `recall-delete`,
Core always sets `RECALL_BIN` to its own executable. Both paths pass through
the child exit code and return 1 if the child fails without an exit code.

If `delete` is missing, `recall session trash --help` and
`recall session delete --help` show installation instructions and exit with 0.
An execution request fails and directs the user to `recall ext install delete`.

Core handles `session forget` and `session unforget` directly.
Forgetting removes the indexed copy and records which native or remote
identities to ignore on sync or import. It leaves native files in place.
Use `recall session forget --list --format json` to inspect these records.
Use `session unforget` with `--source` and `--source-id`, or with `--sync-id`,
to allow indexing again. With `--restore-from`, Core tries the native session
first and can restore an index copy from a single exported record.

### Remote storage

Use an official provider for [remote synchronization](remote-sync.md).
Core owns session identity, revisions and merges. The provider configures
storage through `--recall-remote-configure` and handles `probe`, `list`, `get` and
`put` through `--recall-remote-transport`.

On connect and sync, Core requires an installation record. It reads the
executable's manifest again and compares the name and version with the record.
It also checks CLI compatibility and requires `transport_version: 1`.
A matching record alone cannot prove where the package came from.
See the [transport contract](remote-transport.md) for framing, deadlines and recovery.

### Team queries and retraction

Team uses a dedicated integration in Core. The
[official catalog](https://recall-org.github.io/extensions/catalog.json)
does not list Team. Core can call a compatible Team client if the user
already installed it as a managed package.

`recall session list` can merge Team results into the first page.
`recall search` can also query Team for sessions or, with `--messages`, for message matches.
`recall session show --id` can ask Team for a session that Core cannot resolve
locally. Skipping a source sync does not prevent these calls.
For a report that reads only the local index, use `recall export`.
A local index can include imports and copies from personal remote sync.

Run `recall session retract --id <id> --format json` or press Ctrl+X on a local session in the TUI.
Core excludes the session from Team uploads and records the request in one transaction.
It then asks the installed Team client to deliver the request without starting a service.
Repeating the request for the same local session reuses its `operation_id`.

Read `local_only` for the local exclusion and `team_status` for contact with the client.
Only `team_outcome: deleted` confirms deletion of the tracked copies.
An `anonymized` session still needs maintainer action.
For `pending` or `action_required`, run `recall team status`.
An absent or incompatible client, a timeout or missing upload history can leave the outcome `unconfirmed`.
After you restore access to the original account, run `recall team sync` to retry pending requests.

`recall session retractions [--after <operation_id>] [--limit <count>]` returns one JSON object.
It uses `protocol_version: 2` and `retraction_version: 1`.
The default limit is 256. Valid limits range from 1 through 1000.
Each entry in `records` contains an `operation_id` and a `session_key` in commit order.
The key is the lowercase hexadecimal SHA-256 digest of the UTF-8 local session ID.
Only explicit requests create records. Restoring a local-only flag, moving a session or forgetting it creates no request.

Bind upload history to the database generation in `index_id`.
Save deliveries for the original destinations before you save the last operation ID.
If `has_more` is true, pass that ID to `--after` for the next page.
An unknown ID returns the first page with `reset: true`. Deduplicate by operation ID.
The index keeps requests across restarts and `forget` for its lifetime.
A new database has a different generation. Restoring a backup loses later requests unless Team already saved them.
Keep pending deliveries across either change. Never infer a destination from the current login.

## Manifest

Implement `--recall-extension-manifest` so that it prints one JSON object to
stdout and exits successfully. Core runs the executable during installation.
The manifest command has a five-second deadline and a 2 MiB output limit.

This example shows the required fields for Probe 0.1.2.

```json
{
  "name": "probe",
  "version": "0.1.2",
  "protocol": 2,
  "min_recall": "0.4.0"
}
```

| Field | How to choose it |
| --- | --- |
| `name` | Match the installation name and the suffix of `recall-<name>`. Use ASCII letters, digits and hyphens. Start with a letter or digit. Avoid built-in names. |
| `version` | Set the package's own SemVer version without a `v` prefix. |
| `protocol` | Declare the CLI protocol that the package needs. Core accepts positive versions up to its own version, currently 2. |
| `min_recall` | Set the earliest Recall version that supports every command, option and field the package requires. Test that version. |
| `service_version` | For one [foreground service](#extension-services), declare version 1. Omit this field for ordinary commands. |
| `transport_version` | For a remote storage provider, declare transport version 1. Omit this field for ordinary commands. |

Protocol 2 alone does not guarantee that an option exists.
For example, a package that requires `--since-cursor` and `events-hot` needs
at least Recall 1.1.0 among stable releases. If a provider requires a new
transport version, raise `min_recall` to the first release that supports it.
Core ignores the legacy `commands` field. The catalog supplies the description.

## Protocol contract

Run these commands from a shell with Recall on `PATH`. Replace `SESSION_ID`
with an ID from the list. For an extension that receives `RECALL_BIN`, use
that executable to call back into Recall.

```sh
recall info --format json
recall session list --project all --format json
recall search "query" --project all --format json
recall session show --id SESSION_ID --format json --include metadata,messages,usage,events
recall export --project all --include metadata,messages,usage,events
```

`recall info` reports `protocol_version` and the database and export schema
versions. Parse machine output from stdout. Each JSONL line contains one
complete JSON object. Treat a nonzero exit as failure. Progress, warnings
and diagnostics go to stderr.

Consumers must tolerate additional fields. Removing or renaming a published
field or changing its meaning requires a `protocol_version` increase.
Formatting can change.

### Scope and session reads

Without `--project`, session lists, searches and ordinary exports resolve scope
from the working directory. Pass a path, `owner/repo` or a remote URL to select
a project. Use `--project all` for global results. To refresh all projects first,
run `recall sync --project all`.

- `session list` and `session show` support JSON and JSONL. By default, `search --format json`
  uses the same shape as `session list --query` with JSON output. `search --messages --format json`
  returns individual matches with session ID, sequence, role and excerpt.
- `session show --format json` returns metadata by default. Request `--messages`
  or select fields with `--include`. With `--around-seq`, `--max-chars` or `--cursor`,
  inspect `truncated`, `next_cursor` and `first_message_byte_offset`. A page can
  contain part of a message. Follow the cursor until the last page.
  Reindexing the session invalidates the cursor.
- Session list and detail JSON include `is_import` and `native_bound`.
  A native binding records a confirmed local association on this host.
  It does not guarantee that the file still exists. Team fallback sessions
  have `is_import: true` and `native_bound: false`. Schema 7 exports omit both fields.

### Choose an export

Ordinary `recall export` reads the local index and writes schema 7 sessions
as JSONL. Use `--with-scope` to add a leading scope record.
See [scope and export selection](extension-scope.md) for source filters,
thread roles and usage totals.

| Need | Command or options | Result |
| --- | --- | --- |
| Transfer sessions | `recall export --project all` | Session records for `recall import`. Import accepts schemas 2 through 7. |
| Select fields | `--include metadata,messages,usage,events` | Include `messages` unless you set `--messages none`. Only `usage-ownership` adds `usage_events[].is_counted`. |
| Read updated sessions without removals | `--since-cursor 0 --include metadata,messages,events-hot` | A numeric cursor follows the sessions. This mode skips retractions and reports no deletions. `events-hot` omits raw event attributes. |
| Track copies and removals | `recall export --changes 0 --project all` | A scope record, zero or more `upsert`, `retract` or `delete` records and a separate change cursor. |

For ordinary exports, `--filter-event-files-to-project` restricts file evidence
to the session project. Use `--redact-secrets` to redact detected credentials
and `--strip-host-paths` to reduce host path details in `recall export` and
`recall session export`. Review the output before sharing it.

### Follow changes in Recall 1.2

Use [`recall export wait`](export.md#wait-for-committed-changes) to get a watermark before the first read.
Start with `--changes 0` and a remote URL or `all`. For session metadata and events, run:

```sh
recall export --project github.com/acme/widget --changes 0 --limit 25 \
  --include metadata,messages,events-hot --filter-event-files-to-project
```

Omit the file filter to include file evidence outside the session project.
Omit both options to read conversations without event details.
Change pages always redact detected credentials and strip host paths.

Make sure that the command succeeds and the [page is complete](export.md#implement-the-change-protocol).
Commit the results and the final cursor together. Pass that cursor to the same command until the page is empty.
Then wait from the watermark. Never pass a watermark or a numeric `--since-cursor` value as a change cursor.
Do not pass change records to `recall import`.

## Extension services

Installation leaves automatic startup off. For an installed service such as
Team, run these commands under your own account.

| Command | Result |
| --- | --- |
| `recall services list` | List installed services with the selected version, sign-in setting, worker state and PID. |
| `recall services info team` | Show these details for Team. Use `recall team status` for project sync results. |
| `recall services start team` | Start Team now and at sign-in. Keep a ready worker if its registration still matches. |
| `recall services stop team` | Stop Team and remove its sign-in registration. Keep the package and project configuration. |
| `recall services restart team` | Start a new worker now and at sign-in, even if Team was stopped. |

The operating system runs the versioned executable directly. macOS uses
a LaunchAgent in the graphical login session. Keep the package and its data
on a volume that launchd can access. Linux requires a systemd user manager
(version 243 or later) and cgroup v2. Windows uses Task Scheduler with an
interactive user token. Avoid `%` and `$(` in Windows paths.

`ready` means the operating system reports the worker PID and the worker
reported that same PID. A server outage can still prevent sync.
`starting` means the worker has no matching readiness signal.
`inactive` means the registration has no live worker. After a crash, launchd
throttles restarts to one every 30 seconds. Linux allows four starts in
120 seconds. Windows retries up to three times at one-minute intervals.

If the selected version or Core path changes outside the installer,
`info` can show `mismatch`. Run `recall services restart NAME` from the
current Core installation. If startup fails, Core tries to remove the
registration. If a change stops partway through, run `recall services stop NAME`
and retry the change. See [package updates](extensions/distribution.md#remove-a-package)
for the rules that preserve sign-in registration.

### Implement service version 1

Add `"service_version": 1` to the manifest. Core passes
`RECALL_SERVICE_VERSION=1` and an absolute `RECALL_SERVICE_DIR` during
installation probes and ordinary command dispatch for service extensions.
The directory can hold extension settings. Reserve `registration.json`
and the UUID subdirectories for Core. If an older service must stop
before installation, return `"service_conflict": true` in the probe.
Keep existing intervals before you ask users to remove the old service.

1. Accept `--recall-service-run LAUNCH_DIR RECALL_BIN`. Both paths are absolute.
   Use the second argument for Recall CLI calls.
2. Stay in the foreground. Acquire an exclusive instance lock for the worker lifetime.
   Exit if another instance owns it. Read configuration before announcing readiness.
3. If `LAUNCH_DIR/stop` exists, exit successfully. Otherwise, atomically replace
   `LAUNCH_DIR/ready` with your decimal PID within 15 seconds.
   Repeat this step on each system restart of the worker.
4. Start work after readiness. Keep children in the worker process group.
   On Windows, use a Job Object with `KILL_ON_JOB_CLOSE` and prohibit breakaway.
   Handle business retries and save progress in the extension.
5. Monitor `stop` during work and idle periods. On a stop request, refuse new work,
   save progress, wait for children and exit successfully. Core allows 20 seconds
   for shutdown. A timeout blocks replacement and removal.

Core runs only on demand. `--changes` reads indexed state and can combine
intermediate edits. It neither scans source files nor sends notifications.
A `delete` can mean that a copy left the selected project. It does not prove
that a user requested remote retraction.

## File history compatibility requirements

`file_history.target_project` selects a target file across session projects.
It conflicts with the older session scope parameter `project`.
Without the new selectors, path matching and head, tail and message cursor
reads keep their meanings. In evidence mode, `get_session` requires an explicit
`event_ref` and reads discussion separately.

Use full `events` in export or session detail to get file associations,
visibility, `tool_call_id`, `is_meta` and `command_evidence_status`.
Session topology records `thread_role` and portable `parents`.
Preserve native payloads and evidence across export and import.
Missing evidence in older records means unknown coverage. A command candidate
or a complete scan cannot prove that a command ran or succeeded.
Event rows and Git commits can describe the same edit.

MCP evidence pages contain fragments. Never import a fragment as a complete
session. Imported source locators grant no permission to read native files.
Core owns event backfills.
