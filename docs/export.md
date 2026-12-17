# Import Recall conversations into your app

Run `recall export --changes` on the machine that holds the index. Your app reads JSON Lines from stdout.
Poll for changes and store progress in your app. You need no Recall extension or access to `recall.db`.

## Get the CLI

Run `recall export --help`. Look for `--changes <CURSOR>`. The 1.1.0 release lacks this option.
For a [release](https://github.com/samzong/Recall/releases) with this option, extract the archive and put `recall` on your PATH.
To build from this checkout on macOS or Linux with Rust and Cargo, run these commands at the repository root.

```sh
cargo build --bin recall
export PATH="$PWD/target/debug:$PATH"
recall export --help
```

Use a test index first. Opening an older writable index upgrades it to database schema 36.
Older binaries cannot open the upgraded index. Back up your index before you switch versions.
Plain `export` still writes schema 7 sessions. The older `--since-cursor` skips retractions and sends no deletions.
Do not reuse its numeric cursor or send change records to `recall import`.

## Try two indexes and a retry

Use Python 3.9 or later on macOS or Linux. Run [consume.py](../examples/consume.py) from the repository root.
The demo uses two temporary Recall indexes and a separate, in-memory SQLite destination.
Only the demo imports synthetic sessions, retracts a copy and forgets a copy.

```sh
python3 examples/consume.py
```

The columns show the step, changes received and visible conversations.

```text
first 1 1
retry 1 1
replica 1 1
retract 1 1
forget 1 0
idle 0 0
```

The retry simulates a lost checkpoint. The replica adds a second owner of the same transcript.
The first removal leaves one copy. The second removes the last copy.
The example excludes subagents. If a copy becomes a subagent, the example removes its earlier contribution.

## Connect a real repository

1. In the checkout, run `recall info --format json`. Read `scope.repository.remote`, for example `github.com/acme/widget`.
   Stop if the remote is null. Recall drops ports. Stop if different repositories share a host and path on different ports.
2. Confirm the index, repository, sources and destination with the user. For fresh data, run `recall sync --project .` first.
   Export reads the index. It does not scan agent files.
3. Use one private destination database per user and trusted set of sources. Use one writer per subscription.
   Assign a unique connection name to each index and selection. Keep the same name across restarts.
4. Copy [consume.py](../examples/consume.py) to a private directory outside your checkout.
   In that directory, run this code with your remote.
   Repeat the loop on each poll. A nonzero exit or invalid page raises an exception. Retry from saved progress.

```python
from consume import destination, sync_page

db = destination("conversations.sqlite")
while sync_page(db, "laptop-widget", "github.com/acme/widget"):
    pass
```

Other languages can run the same command directly. Keep stderr separate. Do not log conversation data.

```sh
recall export --project https://github.com/acme/widget --changes 0 --limit 50
```

Use a remote URL for an exact normalized repository match. Only use `--project all` with permission for the entire index.
Add `--source codex,claude-code` to restrict sources. Validate the sorted source IDs in the header if you change the example.
A limit of zero means all changes. A single conversation can still be large.
The command redacts detected credentials and replaces known home and project paths in titles and messages.
Review your data policy before transmission. These transformations cannot guarantee anonymity.

## Watch a repository after sync

For a long-running app, replace the one-time loop with one worker per subscription.
Run this example in the same private directory. Keep the connection name across restarts.
The worker uses `RECALL_BIN` if set. Otherwise it runs `recall` from your PATH.

```python
from consume import Watch

watch = Watch()
watch.run("conversations.sqlite", "laptop-widget", "github.com/acme/widget")
```

The worker reads pages immediately until it gets an empty page. It then polls every 60 seconds.
Recall does not send notifications. If your app runs `recall sync`, call `watch.wake()` when the command exits.
Run the command on a separate thread in the same process. The call to `wake()` returns without waiting for the worker.
The worker also polls for changes from other processes.

In the thread that runs sync, pass the same remote to `sync_project` and `watch.run`.
A failed sync can leave committed changes.

```python
import os
import subprocess

def sync_project(remote):
    binary = os.environ.get("RECALL_BIN", "recall")
    try:
        subprocess.run([binary, "sync", "--project", "https://" + remote], check=True)
    finally:
        watch.wake()
```

A wake-up only requests a read. The worker can combine several requests and never starts a sync.
An empty page says nothing about other repositories or the success of a sync.
To stop the worker after the current page, call `watch.stop()` and join its thread.
If the export fails, `run()` raises an exception. Keep other workers running.
Before you restart with a new `Watch`, resolve the error or [reconcile the index](#recover-and-change-indexes).

## Implement the change protocol

Each page reads one consistent snapshot. Start at `0`. Pass the full returned cursor to the next call.
The stream reports the latest indexed state and can combine intermediate edits. It is not an audit log.

| Record | Fields and action |
| --- | --- |
| `scope` | Require CLI protocol 2 and `changes_version` 1. Validate `remote`, `sources`, `stream_id` and starting revision `after`. Null means all for that filter. |
| `upsert` | Replace the complete copy. Fields include `source`, `title`, `thread_role` and ordered `messages` with `seq`, `role`, `content` and nullable `timestamp`. |
| `retract` | The local copy is no longer shareable. Remove its contribution, including derived summaries and embeddings. |
| `delete` | The copy left this selection or the index. Remove only that contribution. Never delete the source file. |
| `cursor` | Require one final line with `count` equal to the number of changes. The cursor is `<stream_id>.<last_revision>`. An empty page retains the starting revision. |

Every change has `stable_id`, `copy_id` and `revision`. Both removal types contain only those fields and `record_type`.
Revisions are decimal strings. Compare them as integers within one stream. Gaps are normal.
Reject missing boundaries, unknown records, mismatched scope and non-increasing revisions before you commit anything.

### Match conversations and protect other copies

- Recall hashes the source and its native session ID into `stable_id`. It survives a rebuild if both values stay the same.
  A source can reuse an ID. Equal IDs alone cannot prove that two conversations match.
- Track each contribution by `(connection, stream_id, copy_id, stable_id)`. The copy ID is the local Recall session ID.
  Equal transcripts with the same stable ID share one visible conversation in the example.
  Different transcripts with the same stable ID stay in `copies` and disappear from the view until you resolve the conflict.
  Find conflicts with `SELECT stable FROM copies GROUP BY stable HAVING count(DISTINCT body) > 1`.
- Recompute each affected conversation from its remaining authorized copies. Remove derived data that depended on a withdrawn copy.
  If your app also captures the same source directly, exclude that source or reconcile ownership before you merge.
  Never infer deletion from an empty page.

### Recover and change indexes

Commit all writes and the cursor together. If your service cannot do that, persist an outbox with the cursor.
Use `(connection, stream_id, revision)` to deduplicate deliveries. Process them in order. Reject stale writes after removals.
A repeated page can contain newer changes. Always retry from the last committed cursor.

A different index generation, repository or source selection invalidates the cursor.
After a rebuild, stage a new subscription from `0`. Compare its copies with the old subscription before you switch.
Retire the old subscription and its contributions together after you confirm the replacement.
A database clone preserves its generation. Give each independently updated clone its own connection name and checkpoint.
After a backup restore, reconcile from `0` even if Recall accepts the old cursor.

Removal markers persist in the index. They cannot reconstruct deletions before the schema upgrade or after index loss.
Keep a separate removal path in your app. A session that remains indexed can still appear after its source file disappears.
An ordinary `recall import` can drop a local-only flag. Require permission for each connected index.
