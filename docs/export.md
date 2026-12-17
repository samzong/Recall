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

Save this block as `consume.py`. Use Python 3.9 or later on macOS or Linux.
The demo uses two temporary Recall indexes and a separate, in-memory SQLite destination.
Only the demo imports synthetic sessions, retracts a copy and forgets a copy.

```python
import json
import os
import re
import sqlite3
import subprocess
import tempfile


def destination(path):
    db = sqlite3.connect(path)
    db.executescript("""
        CREATE TABLE IF NOT EXISTS progress (
            connection TEXT PRIMARY KEY, cursor TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS copies (
            connection TEXT, stream TEXT, copy TEXT, stable TEXT, body TEXT NOT NULL,
            PRIMARY KEY (connection, stream, copy, stable));
        CREATE VIEW IF NOT EXISTS conversations AS
            SELECT stable, min(body) AS body FROM copies
            GROUP BY stable HAVING count(DISTINCT body) = 1;
    """)
    return db


def read_page(remote, cursor, env=None):
    result = subprocess.run(
        ["recall", "export", "--project", "https://" + remote,
         "--changes", cursor, "--limit", "50"],
        env=env, capture_output=True, check=True)
    head, *events, tail = map(json.loads, result.stdout.splitlines())
    stream = head["stream_id"]
    if (head["record_type"] != "scope" or head["changes_version"] != 1
            or head["protocol_version"] != 2 or head["remote"] != remote
            or head["sources"] is not None or not re.fullmatch("[0-9a-f]{64}", stream)):
        raise ValueError("Unexpected change stream")
    last = int(head["after"])
    if (cursor == "0" and last != 0) or (cursor != "0" and cursor != f"{stream}.{last}"):
        raise ValueError("Unexpected starting position")
    for event in events:
        revision = int(event["revision"])
        if (revision <= last or not event["copy_id"]
                or not re.fullmatch("[0-9a-f]{64}", event["stable_id"])
                or event["record_type"] not in ("upsert", "retract", "delete")):
            raise ValueError("Invalid change")
        last = revision
    if (tail["record_type"] != "cursor" or tail["count"] != len(events)
            or tail["cursor"] != f"{stream}.{last}"):
        raise ValueError("Incomplete change page")
    return stream, events, tail["cursor"]


def sync_page(db, connection, remote, env=None):
    row = db.execute("SELECT cursor FROM progress WHERE connection=?", (connection,)).fetchone()
    cursor = row[0] if row else "0"
    stream, events, next_cursor = read_page(remote, cursor, env)
    with db:
        for event in events:
            key = (connection, stream, event["copy_id"], event["stable_id"])
            if event["record_type"] == "upsert" and event["thread_role"] != "subagent":
                body = json.dumps([(m["seq"], m["role"], m["content"]) for m in event["messages"]])
                db.execute("INSERT OR REPLACE INTO copies VALUES (?,?,?,?,?)", (*key, body))
            else:
                db.execute("DELETE FROM copies WHERE connection=? AND stream=? "
                           "AND copy=? AND stable=?", key)
        db.execute("INSERT OR REPLACE INTO progress VALUES (?,?)", (connection, next_cursor))
    return events


def demo():
    if os.name != "posix":
        raise SystemExit("Run this demo on macOS or Linux")
    remote = "example.org/acme/widget"
    sample = {
        "record_type": "session", "schema_version": 7,
        "session": {"source": "codex", "source_id": "example",
                    "title": "Batch reads", "started_at": 1700000000000,
                    "repo_remote": remote},
        "messages": [{"seq": 0, "role": "user", "content": "Why batch reads?"}],
    }
    db = destination(":memory:")

    def step(label, connection, env):
        events = sync_page(db, connection, remote, env)
        total = db.execute("SELECT count(*) FROM conversations").fetchone()[0]
        print(label, len(events), total)
        return events

    with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
        left, right = [{"PATH": os.environ["PATH"], "HOME": h, "XDG_DATA_HOME": h}
                       for h in (a, b)]
        for env in (left, right):
            subprocess.run(["recall", "import", "-"], input=json.dumps(sample).encode(),
                           env=env, capture_output=True, check=True)
        first = step("first", "left", left)[0]
        with db:
            db.execute("DELETE FROM progress")
        step("retry", "left", left)
        second = step("replica", "right", right)[0]
        for action, event, connection, env in (("retract", first, "left", left),
                                                ("forget", second, "right", right)):
            subprocess.run(["recall", "session", action, "--id", event["copy_id"]],
                           env=env, capture_output=True, check=True)
            step(action, connection, env)
        step("idle", "right", right)


if __name__ == "__main__":
    demo()
```

Run `python3 consume.py`. The columns show the step, changes received and visible conversations.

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
4. In the directory with `consume.py`, run this code with your remote and a private database path.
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
