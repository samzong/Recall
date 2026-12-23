# Remote Synchronization

Status: implementation contract.

## User contract

Recall connects one local installation to one remote library. The default provider
is Cloudflare R2 through its S3 API. Other managed providers may be installed;
multiple configured remotes and connection aliases are outside this delivery.

The interactive entrypoint is `recall remote connect`. It collects provider
configuration, an explicitly confirmed session scope, and a readable host name.
It saves configuration without uploading sessions. Connect uses `r2` when
`--provider` is absent and displays `Storage: <provider>`. Subsequent
`recall remote sync` calls scan that saved scope and exchange indexed session
data. Running from another working directory does not change the saved scope.
Local `recall sync` and skip-existing `recall import` retain their meanings.

Local `excluded_paths` also apply to received replicas and indexed sessions
from disabled sources. Core removes excluded sessions and their unreferenced
revisions from the local index. Cached location metadata can remain locally.
Core does not delete remote objects. A later synchronization can download an
excluded replica again, then remove it locally before upload.

`recall session forget` removes a session from the local index and records its
portable sync IDs in `ignored_sync_ids`. Later remote synchronization runs skip
revisions for ignored sync IDs during remote pull and do not delete remote
objects. `recall session unforget` removes the tombstone and clears
`remote_full_scan` so the next remote synchronization enumerates remote objects
again.

Core owns session identity, merging, index transactions, local scan ownership,
and synchronization/recovery orchestration. A managed `recall-<provider>` owns
provider configuration, SDK calls, and object transport. Extensions never
access Recall's database. The [extension boundary](extensions.md#boundary)
still applies.

Session discovery and detail must expose a readable, evidenced native source
host. A stable internal host ID is distinct from its editable display name.
Receiving or uploading a replica does not change its recorded native source.
Unknown legacy origins remain unknown. An observed native location does not
establish where the session was originally created. Native continuation from a
replica is outside this delivery.

### Commands

```sh
recall remote connect
recall remote sync
recall remote sync --format json
recall remote status
recall remote status --format json
recall remote sync schedule install --interval 30m
recall remote sync schedule status
recall remote sync schedule uninstall
recall remote disconnect
recall info --format json
```

Connect prompts for an explicit upload scope and suggests the system hostname
as an editable display name. The provider then collects its destination and
credential profile. There is no connection name or separate host registration.
The host UUID survives reconnects, renames, and disconnects.

For scripts, supply every required setting:

```sh
recall remote connect --provider r2 --project all --host-name macbook -- \
  --endpoint https://ACCOUNT_ID.r2.cloudflarestorage.com \
  --bucket recall-private --prefix recall/ --credential-profile recall-r2
```

`--project` accepts an absolute or relative directory, an existing repository
selector, or `all`. The resolved selection is saved; relative directories become
absolute before saving. Uploads include indexed records in this selection and
their retained revisions. Downloads read the connected remote library. Selecting
a narrower upload scope does not remove previously published objects.

`sync --format` accepts `text` (default) and `json`. JSON contains `downloaded`
and `uploaded` object counts and `sessions_with_alternatives`. Diagnostic output
goes to stderr. `info` reports the configured connection, saved scope, and host;
it does not perform a network health check. `remote status` reads local settings
only and does not contact the provider. JSON returns the settings object or
`null` when no settings exist.

### Scheduled remote sync

Remote scheduling is opt-in. `recall remote sync schedule install` installs a
user-level scheduled job and starts the first remote sync immediately. Each run
executes `recall remote sync`, which scans the saved upload scope before
exchanging objects. It does not run global local sync.

The interval defaults to `30m`. Use integer `s`, `m`, or `h` units, from 60 to
2147483647 seconds on macOS and Linux, and from 60 seconds to 31 days
(`2678400s`) on Windows. Schedule commands reject `--format`.

On macOS, Recall installs user LaunchAgents under `~/Library/LaunchAgents/`:
`io.github.recall-org.recall.sync.plist` for local sync and
`io.github.recall-org.recall.remote-sync.plist` for remote sync. Logs go to
`~/Library/Logs/recall/sync.{stdout,stderr}.log` and
`~/Library/Logs/recall/remote-sync.{stdout,stderr}.log`.

On Linux, Recall installs `systemd --user` service and timer units in the user
manager configuration directory (normally `~/.config/systemd/user/`):
`recall-sync.{service,timer}` for local sync and
`recall-remote-sync.{service,timer}` for remote sync. Logs go to
`${XDG_STATE_HOME:-~/.local/state}/recall/logs/`. Linux scheduling requires
`systemd` 240 or newer with an active user manager. On systems without
`systemd --user`, the command exits with an error and writes no files. On
headless SSH sessions with user lingering disabled, scheduled runs pause after
logout until you enable lingering with `loginctl enable-linger`.

On Windows, Recall registers per-user Windows Task Scheduler tasks named
`RecallSync-<SID>` for local sync and `RecallRemoteSync-<SID>` for remote sync.
Each task invokes `conhost.exe --headless` with Recall's internal runner to
prevent console window flashes, append logs under `%LOCALAPPDATA%\recall\logs\`,
and record the last exit code under `%LOCALAPPDATA%\recall\schedules\`. Desktop
logon sessions register with `InteractiveToken` and require no administrator
privileges. Non-interactive Session 0 environments register with `S4U`.

Local and remote schedules stay independent. Each schedule has its own interval
and load state. Installing, updating, or uninstalling one does not change the
other. Repeat install with `--interval` to change an interval. Uninstall retains
logs and the remote connection.

Core resolves the storage provider from its managed extension directory without
PATH lookup. On macOS, the plist sets `HOME` and a fixed `PATH`
(`/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin`). On Linux,
the service inherits the `systemd --user` environment and sets `HOME`, `PATH`
(including a nonstandard `git` directory), `XDG_CONFIG_HOME`, `XDG_DATA_HOME`,
and `XDG_STATE_HOME`. On Linux, the service also unsets `AWS_ACCESS_KEY_ID`,
`AWS_SECRET_ACCESS_KEY`, and `AWS_SESSION_TOKEN`. On Windows, the scheduled
runner inherits the user registry environment and clears those same three
variables. Scheduled remote sync then reads saved AWS profiles and credential
files the same way on all platforms.

For remote sync, all three platforms preserve `AWS_PROFILE`,
`AWS_DEFAULT_PROFILE`, `AWS_SHARED_CREDENTIALS_FILE`, and `AWS_CONFIG_FILE` when
set during install. Relative AWS file paths become absolute. Reinstall the
schedule after you change those paths. Schedule files never store credential
values, and scheduled runs do not load shell profiles.

Connect before installing the schedule. If no remote connection exists, the job
exits with code 1 and writes the diagnostic to `remote-sync.stderr.log`. Install
success means the native scheduler accepted and started the job, not that remote
sync succeeded. `status` reports the last exit code, log paths, and log
modification times. Inspect stderr for the failure reason. A modification time
alone does not prove success. Disconnect does not uninstall the schedule.
Reconnect or uninstall it to stop repeated disconnected failures.

Both sync jobs use the existing exclusive sync lock. If they overlap, one waits
for the other. Native schedulers skip or pause interval events during sleep or
an active run. This schedule does not guarantee a fixed freshness deadline.

### Identity and retained revisions

The local query UUID, portable synchronization UUID, and native source ID have
different owners. A replica gets a local query UUID and preserves the portable
identity. A matching native source ID alone never gives it a scanner binding.
Native scans and native continuation use confirmed local bindings.

Historical imports retain their existing provisional scanner binding. They can
be associated automatically only when exactly one such import matches both
`source` and `source_id` and the entire normalized indexed snapshot. The snapshot
includes metadata, messages, usage, events, and topology; only the local query
UUID is removed for comparison. Zero or multiple matches remain separate.
This rule accepts the rare possibility of independent sessions having exactly
the same native IDs and complete indexed content. Matching does not establish
the original creator or invent a source host.

Each content revision contains a full schema-7 export record, a portable identity,
an optional parent revision digest, and portable parent-session references.
It requires all message, usage, and event arrays, including empty arrays. A
revision is the complete indexed snapshot, not a promise that an adapter captured
every native field. Old partial exports cannot restore fields they never carried.

Objects use SHA-256 content addresses. The digest is always the SHA-256 of the
uncompressed JSON, whatever the encoding of the stored bytes:

```text
v1/revisions/<sha256>.json
v1/revisions/<sha256>.json.zst
v1/revisions/<sha256>.delta-<parent>.zst
v1/metadata/<sha256>.json
```

Core uploads each revision in one of two compressed forms. A `.json.zst` object
is a zstd frame of the revision JSON. A `.delta-<parent>.zst` object is a zstd
frame that uses the uncompressed parent revision as its reference prefix. Core
uploads a delta only after the parent is confirmed on remote storage.
Core uploads parent revisions before their children. If a parent is missing
or revisions form a cycle, core uploads complete `.json.zst` snapshots.
The delta must also be smaller than the `.json.zst` form.
Metadata objects stay uncompressed. Core still reads `.json` revisions that
earlier versions uploaded.

Metadata carries evidenced locations or a strict legacy-association proof
referencing two identical snapshots. Association proofs propagate when the old
import was already published. Host names and location observations are separate
from content revisions, so renaming a host does not create a content branch.
An unchanged native path retains its observation timestamp; it is not a heartbeat.

Core retains each object locally, compressed or uncompressed. A known
descendant can update an indexed replica; an older revision cannot roll it back.
Concurrent revisions remain available as complete snapshots while ordinary
queries and usage count one row per proven logical session. A preexisting local
selection is retained when concurrent descendants prevent a unique update. A new
replica uses digest ordering for its initial display selection; this does not
rank correctness or recency. Network revisions never overwrite a confirmed native scanner binding.

Full synchronization enumerates `v1/revisions/` and `v1/metadata/`. Core lists
the two prefixes in parallel and follows empty pages that carry a continuation
cursor. Repeated cursors and malformed or unsupported objects under these
prefixes fail the operation. Core ignores keys outside these prefixes. Core maps
each listed key to its digest. If the library holds more than one encoding of a
revision, core downloads only one of them. It prefers a form that does not need
a parent. A delta whose parent is not cached locally waits for the parent in the
same synchronization. If a delta still lacks its base after downloads finish,
synchronization fails. There is no remote deletion. Missing objects within the
upload scope are restored from the retained local bytes during full enumeration.

Core records which local sessions changed since the last synchronization. It
rebuilds snapshots and merges revisions only for those sessions. When the remote
snapshot format changes, the first synchronization rebuilds snapshots for every
session in the upload scope. When the remote merge format
changes, it merges every session. A routine binary upgrade does not trigger
either operation. After a change of the upload scope, it rebuilds snapshots
for every session in the new scope.
Each data object is limited to 512 MiB. Sync downloads and uploads run up to 16
objects at a time. Each sync transport operation has a 120-second deadline plus
one second per 64 KiB of the object it transfers. This allows each of 16
concurrent transfers to average 64 KiB/s, which is a 1 MiB/s link shared evenly;
provider retries and conflict verification consume the same budget. A transient
get failure is retried at most twice. Configuration probes have a 30-second
deadline.

Downloaded objects are verified before caching; applying revisions and metadata
is transactional. A failed transfer may leave verified cached objects or
completed immutable uploads. Retrying resumes through journal discovery or full
enumeration, pending journal state, and idempotent puts. No native harness
files, credentials, user configuration, or embedding vectors are uploaded.

### Journal discovery

Recall also writes immutable discovery records under `v1-index/`:

- `v1-index/writers/<writer_epoch>.json` registers a random writer UUID and initial sequence `1`.
- `v1-index/journal/<writer_epoch>/<sequence_20_digits>.json` records up to 256 published payloads within 1 MiB of JSON.
- Each journal record contains its sequence, previous record digest, physical payload keys, canonical digests, sizes, and delta bases.

The writer saves pending work locally before publication. It publishes payloads
before the writer registration and journal record. An interrupted publication
retries the same sequence and bytes. If a restored database reuses an immutable
key with different bytes, Recall allocates a new writer UUID and starts at `1`.
The writer UUID is independent of the host display name.

Readers follow each writer sequence until the provider explicitly reports a
missing object. They commit the cursor with verified cached payloads, remote
presence for downloaded entries, and pending merge work. Invalid records, broken
chains, unavailable payloads, and transport errors leave the affected cursor
unchanged and fall back to full enumeration in the same sync.

Within an initialized remote epoch and matching path-exclusion set, normal
`recall remote sync` uses journal discovery for 24 hours after a completed full
enumeration, skipping full `v1/revisions/` and `v1/metadata/` listing when at
least one writer is registered under `v1-index/writers/`. Fast-path uploads reuse
confirmed remote presence to skip duplicate uploads and keep parent delta
compression. A new or rotated remote epoch, excluded-path change or session
purge, empty writer registry, journal error, or 24-hour reconciliation interval
runs full enumeration to reconcile missing objects and writes from pre-journal
clients. Enumeration keeps parallel payload downloads.
Both discovery paths reuse verified cached payloads without downloading them
again. Journal readers remove temporary payload files after each chunk. The `v1`
payload format, digests, and transport protocol stay unchanged.

Schema 31 stores writer state, reader cursors, and a rebuildable local scan
cache. On macOS, Codex scans replay persistent FSEvents before reusing cached
file metadata. The cache includes every rollout component and its session IDs.
Dirty directories are scanned again, and complete inventories include cached
members from unchanged directories. Files from active or failed session parses
stay marked dirty in the cache so the next scan rechecks them while unchanged
directories remain cached. A missing event history, changed volume or
root identity, parser change, forced scan, or 24-hour reconciliation interval
requires a full scan. Incomplete inventories cannot delete indexed sessions or
advance the scan cursor. Linux and Windows use full directory scans.

### Local database upgrade

[Recall 1.2 backup and restore](../README.md#back-up-and-restore-the-index)

Schema 17 preserves existing query UUIDs and their indexed data while moving
native uniqueness into scanner bindings. For upgrades from schemas 1 through 16 only,
Core creates a consistent SQLite backup beside the database and reports its
path on stderr. Read-only consumers require an upgraded index. Run the new
`recall info` to upgrade the default index.

Rolling back to a binary older than schema 17 requires that binary and the
pre-upgrade backup together. Do not point the old binary at the upgraded index.
Disconnect stops future exchanges without deleting cached sessions, remote
objects, host identity, or credentials.

Schema 18 stores newly cached remote objects zstd-compressed and records their
original size. Rows cached by earlier versions stay readable unchanged. The
upgrade from schema 17 only adds columns and creates no backup. Once the new
binary caches a compressed row, Recall 0.6.6 and earlier fail `recall remote
sync` and fail `recall session show` for affected sessions. The index stays
readable by the newer binary; reinstall it to recover.

Recall 0.6.6 and earlier fail `recall remote sync` with `invalid remote object
name` when the remote library contains a `.json.zst` or `.delta-` object. Upgrade
every host that synchronizes with the library before a newer host uploads.

Schema 19 adds the tables and triggers that record changed sessions. The upgrade
from schema 18 only adds tables, triggers, an index, and a column, and creates
no backup. Older binaries do not remove the triggers, so the index keeps a
record of changes that an older binary makes.

## Process interfaces

See [remote transport](remote-transport.md) for provider installation checks,
configuration, transport framing, operations, keys, and error codes.

## R2 verification requirements

R2's documented S3 surface includes ListObjectsV2, GetObject, PutObject, and
conditional writes. Region is `auto`. Immutable puts use `If-None-Match: *`;
an already-existing object is read and verified before reporting idempotent
success. Same-key rate limiting requires bounded backoff. These claims must
also be checked against the pinned SDK and an explicitly authorized isolated
R2 test space.

Sources: [S3 compatibility](https://developers.cloudflare.com/r2/api/s3/api/),
[consistency](https://developers.cloudflare.com/r2/reference/consistency/),
[limits](https://developers.cloudflare.com/r2/platform/limits/), and
[error codes](https://developers.cloudflare.com/r2/api/error-codes/).

Local validation must cover malformed/oversized responses, missing plugins,
version mismatches, deadline enforcement, blocked pipes, nonzero exits,
configuration failure, partial downloads, unknown write outcomes, duplicate
pages, concurrent immutable writes, and recovery after missing remote objects.

Data-layer acceptance additionally requires old-database migration, evidenced
legacy-copy matching, independent native-ID collisions, retained forks, complete
versus partial records, nonduplicated usage, and protection from every local
scan deletion path. Changing a host display name must not create new sessions.

Two local test databases do not constitute two-machine acceptance. Delivery
requires exact core/provider source and binary fingerprints, two actual hosts,
a real authorized remote, and offline CLI/TUI/MCP searches that show the correct
native source host. No cloud resources, private-session uploads, remote deletion,
global installation, merge, or release are authorized by this document.
