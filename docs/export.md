# Import Recall conversations into your app

Run `recall export --changes` on the machine that holds the index. Your app reads JSON Lines from stdout.
Wait for changes and store progress in your app. You need no Recall extension or access to `recall.db`.

## Get the CLI

Use [Recall 1.2](https://github.com/recall-org/Recall/releases) or later on your PATH.
Before the first run, [back up your index](../README.md#back-up-and-restore-the-index).
Run `recall export --help` to find `--changes <CURSOR>`.

Plain `export` still writes schema 7 sessions. The older `--since-cursor` skips retractions and sends no deletions.
Do not reuse its numeric cursor or send change records to `recall import`.

## Export ATIF v2.0 trajectories

Pass `--format atif-v2` to `recall export` to write an ATIF v2.0 `trajectories` NDJSON document to stdout.
When you omit `--format` or pass `--format recall-v7`, Recall writes the unchanged schema 7 JSON Lines format.
Each ATIF v2.0 export begins with a line-1 `meta` record, followed by `session`, `trajectory`, and 1-based `step` records for each selected session.
When zero sessions match your filter, Recall still writes the line-1 `meta` record.

```sh
recall export --format atif-v2 --project github.com/acme/widget --redact-secrets --strip-host-paths > trajectories.atif.jsonl
```

Recall stores disjoint token buckets in `recall.db` and converts them to inclusive ATIF v2.0 token counts during export.
In ATIF v2.0 output, `input_tokens` includes `cache_read_tokens` and `cache_write_tokens`, and `output_tokens` includes `reasoning_tokens`.
Recall folds matching `tool_result` events into their call `action` by `tool_call_id` to populate `output`, `errored`, and `end_time`.
Recall preserves source-specific metadata under `extensions["io.github.recall-org.recall"]` on `meta`, `session`, `trajectory`, `step`, and `action` records.

You can combine `--format atif-v2` with standard filters and privacy flags:

- Filter flags: `--source`, `--time`, `--project`, `--thread-role`, and `--limit`.
- Privacy flags: `--reject-secrets`, `--redact-secrets`, `--strip-host-paths`, and `--filter-event-files-to-project`.
- Redaction tracking: `--redact-secrets`, `--strip-host-paths`, and `--filter-event-files-to-project` populate `modified_fields` on affected trajectory, content part, and action records.

Do not combine `--format atif-v2` with `--changes`, `--since-cursor`, `--messages none`, `--messages preview`, `--with-scope`, or `--include`.
Those flags belong to schema 7 or the change feed, so Recall exits with an error and writes nothing to stdout.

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

## Wait for committed changes

Run `recall export wait --help` to make sure that your build supports notifications.
Each call returns one JSON object. Two apps can watch the same projects independently.
A watermark records what you observed across projects. Each change cursor records what you processed in one stream.

1. Get the initial watermark before reading any pages.
2. Read each stream from its saved cursor until you get an empty page.
3. Pass the original watermark to the next wait. Keep the same project order.
4. Save the new watermark in memory. Read the affected streams again. Repeat from step 3 with this watermark.

```sh
recall export wait --project https://example.org/a/one --project https://example.org/a/two
```

Set `mark` to the returned `watermark`. After the initial reads, run the next command.

```sh
recall export wait --project https://example.org/a/one --project https://example.org/a/two --after "$mark" --timeout-ms 60000
```

For example, if the second project changes, the result has this shape. The example shortens the watermark.

```json
{"wait_version":1,"status":"changed","changed":[1],"watermark":"…"}
```

| Status | Action |
| --- | --- |
| `initial` | Read all selected streams. The first call returns immediately. |
| `changed` | Read the projects at the zero-based positions in `changed`. One position can cover multiple commits. |
| `timeout` | No selected project changed. Recheck progress periodically and after resume. |
| `reset` | The index generation, selection or watermark failed validation. Recheck every stream from saved progress. |

Only `changed` returns a nonempty list. All four results exit successfully.
Treat the watermark as opaque. Never use it as a cursor.
On failure, discard incomplete output and restart from step 1.
If a cursor fails validation, pause that stream and [reconcile it](#recover-and-change-indexes). Continue other streams.
After a backup restore, reconcile even if the cursor still works.

Use a remote URL or `all` for `--changes`. For ordinary exports, you can also watch an absolute directory and its children.
Directory selection follows the native session filter of an absolute path export.
To cover a checkout with an origin, watch both the root directory and its remote URL.
Combine matching positions before you export that checkout once.

The timeout defaults to 60000 milliseconds. Use 0 for an immediate result or up to 300000 for a longer wait.
Allow extra time for process startup and index access. To cancel, terminate the child and wait for it to exit.
A wait never scans sources or starts a service. It reports committed session writes, moves, retractions and deletions.
A failed sync can leave committed changes. A change to indexed events advances the session revision even when the messages stay the same.

## Watch a repository after sync

Use one worker per independent subscription with [consume.py](../examples/consume.py).
Run this example in the same private directory. Keep the connection name across restarts.
The worker uses `RECALL_BIN` if set. Otherwise it runs `recall` from your PATH.

```python
from consume import Watch

watch = Watch()
watch.run("conversations.sqlite", "laptop-widget", "github.com/acme/widget")
```

The worker takes a watermark before its first read and waits after each empty page.
It rechecks progress after 60 seconds without a notification. A sync in another process can wake it earlier.
You can still call `watch.wake()` in your app to request an immediate read.
To cancel a wait, call `watch.stop()` and join the worker thread. A page in progress finishes first.
If an export fails, `run()` raises an exception. Resolve the error before restarting that worker.

## Implement the change protocol

Each page reads one consistent snapshot. Recall 1.2 uses CLI protocol 2. Start at `0`. Pass the full returned cursor to the next call.
The stream reports the latest indexed state and can combine intermediate edits. It is not an audit log.

| Record | Fields and action |
| --- | --- |
| `scope` | Validate `protocol_version`, `index_id`, `remote`, `sources`, `include`, `filter_event_files_to_project`, `stream_id` and starting revision `after`. A null remote or source list selects all. |
| `upsert` | Replace the complete copy. Fields include `source`, `title`, `thread_role` and ordered `messages` with `seq`, `role`, `content` and nullable `timestamp`. |
| `retract` | The local copy is no longer shareable. Remove its contribution, including derived summaries and embeddings. |
| `delete` | The copy left this selection or the index. Remove only that contribution. Never delete the source file. |
| `cursor` | Require one final line with `count` equal to the number of changes. The cursor is `<stream_id>.<last_revision>`. An empty page retains the starting revision. |

Every change has `stable_id`, `copy_id` and `revision`. Both removal types contain only those fields and `record_type`.
Revisions are decimal strings. Compare them as integers within one stream. Gaps are normal.
Reject missing boundaries, unknown records, mismatched scope and non-increasing revisions before you commit anything.

For example, an empty page at the start of a stream has two lines. The example shortens the IDs.

```jsonl
{"record_type":"scope","protocol_version":2,"index_id":"a1…","remote":"github.com/acme/widget","sources":null,"include":null,"filter_event_files_to_project":false,"stream_id":"b2…","after":"0"}
{"record_type":"cursor","count":0,"cursor":"b2….0"}
```

### Include session metadata and events

For a schema 7 session with ordered messages and events, use this exact field list.

```sh
recall export --project github.com/acme/widget --changes 0 --limit 25 \
  --include metadata,messages,events-hot --filter-event-files-to-project
```

By default, `include` is null and `filter_event_files_to_project` is false.
With the field list above, `include` is `metadata,messages,events-hot`. Only this selection accepts the optional file filter.
A change to the index, selection, fields or file filter requires a separate cursor.
For this selection, each upsert carries `schema_version`, `session`, `messages`, an empty `usage_events` array and `events`.
Recall applies secret redaction and host path stripping. The optional file filter limits file evidence to the session project.
Review free text before sharing. Redaction cannot detect all sensitive data.

The `prior_removal` flag reports whether the index records a removal for this copy.
A move can set this flag even if the consumer never read the previous project.
A false value cannot prove permission to share history after an index rebuild.
Both field selections use the same removal records and page boundaries.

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
