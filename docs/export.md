# Import Recall conversations into your app

Run `recall export` on the machine that holds the index. Your app needs only the Recall CLI.
You can read its JSON Lines output from any language without installing a Recall extension.
Keep your own conversation store and progress marker (cursor). Do not open `recall.db`.

## Try a first import and a retry

Download the [Recall 1.1.0 archive](https://github.com/samzong/Recall/releases/tag/v1.1.0) for your platform.
Extract `recall` and put it on your PATH.
The example uses Python 3.9 or later on macOS or Linux. It needs no Python packages or agent accounts.

```sh
recall --version
python3 --version
```

Save the following block as `consume.py` in an empty directory.
The demo creates a temporary Recall index with two synthetic conversations.
It keeps the destination in memory and removes the temporary index on exit.

```python
import json
import os
import subprocess
import tempfile


def read_page(remote, after, env=None):
    command = [
        "recall", "export", "--project", "https://" + remote,
        "--with-scope", "--include", "metadata,messages",
        "--redact-secrets", "--strip-host-paths",
        "--since-cursor", after, "--limit", "50",
    ]
    result = subprocess.run(command, env=env, capture_output=True, check=True)
    header, *records, trailer = map(json.loads, result.stdout.splitlines())
    if header["record_type"] != "scope" or header["protocol_version"] != 2:
        raise ValueError("Expected a protocol 2 scope")
    scope = header["scope"]
    if (scope["kind"] != "repository" or scope["directory"] is not None
            or scope["repository"]["remote"] != remote):
        raise ValueError("Unexpected project scope")
    if trailer["record_type"] != "cursor" or trailer["protocol_version"] != 2:
        raise ValueError("Expected a protocol 2 cursor")
    cursor = trailer["cursor"]
    if not isinstance(cursor, str) or not cursor.isascii() or not cursor.isdecimal():
        raise ValueError("Invalid cursor")
    if (records and int(cursor) <= int(after)) or (not records and cursor != after):
        raise ValueError("Inconsistent cursor")

    page = {}
    for record in records:
        if record["record_type"] != "session" or record["schema_version"] != 7:
            raise ValueError("Expected a schema 7 session")
        session = record["session"]
        if session["repo_remote"] != remote or session.get("local_only"):
            raise ValueError("Unexpected session scope")
        if session["topology"]["thread_role"] == "subagent":
            continue
        page[session["id"]] = [
            (m["seq"], m["role"], m["content"]) for m in record["messages"]
        ]
    return page, cursor


def demo():
    if os.name != "posix":
        raise SystemExit("Run this demo on macOS or Linux")
    remote = "example.org/acme/widget"
    threads = {}
    with tempfile.TemporaryDirectory() as home:
        env = {"PATH": os.environ["PATH"], "HOME": home, "XDG_DATA_HOME": home}
        after = "0"
        for step in ("first", "retry", "next", "idle"):
            if step in ("first", "next"):
                sample = {
                    "record_type": "session", "schema_version": 7,
                    "session": {"source": "codex", "source_id": step,
                                "title": step, "started_at": 1700000000000,
                                "repo_remote": remote},
                    "messages": [{"seq": 0, "role": "user", "content": "Why batch reads?"},
                                 {"seq": 1, "role": "assistant", "content": "To bound memory."}],
                }
                subprocess.run(["recall", "import", "-"], env=env, check=True,
                               input=json.dumps(sample).encode(), capture_output=True)
            page, cursor = read_page(remote, after, env)
            threads.update(page)
            print(step, "received", len(page), "stored", len(threads))
            if step != "first":
                after = cursor


if __name__ == "__main__":
    demo()
```

Run `python3 consume.py`. Expect these counts.

```text
first received 1 stored 1
retry received 1 stored 1
next received 1 stored 2
idle received 0 stored 2
```

The first pass deliberately leaves the cursor at `"0"` to simulate a crash after the write.
The retry replaces the same conversation. The next pass adds a distinct conversation with identical text.
The idle pass receives no sessions.

## Connect a real repository

1. In the checkout, run `recall info --format json`. Expect `protocol_version` 2 and `schemas.export_record` 7.
   Read `scope.repository.remote`, for example `github.com/acme/widget`. If the scope or repository is null, stop.
2. Confirm the repository and destination with the user. Recall drops the port from the remote.
   If different repositories share the same host and path on different ports, stop. This selector cannot separate them.
3. If the user needs fresh history, run `recall sync --project .` in the checkout.
   Export reads the current index. It does not scan agent files.
4. Use `from consume import read_page` in your app. Call `page, cursor = read_page(remote, after)` without the demo environment.
   Pass the normalized remote without a scheme. Start with `after = "0"`.
5. Save each conversation in `page` under its local session ID. Each value is an ordered list of `(seq, role, content)` tuples.
   The example buffers up to 50 sessions per call. A single long session can still use substantial memory.
6. Save the returned cursor after the writes succeed. Use it as `after` on the next call.
   Repeat until the cursor stays the same. A page of subagents can advance the cursor even when `page` is empty.

For other languages, run the equivalent command below with the confirmed remote.
Its stdout contains private conversations. Read it through a pipe and keep stderr separate.

```sh
recall export --project https://github.com/acme/widget --with-scope \
  --include metadata,messages --redact-secrets --strip-host-paths \
  --since-cursor 0 --limit 50
```

The URL selects sessions with that exact normalized remote. Sessions without a matching remote do not qualify.
If the first page is empty, compare the remote with `sessions[].repo_remote` from `recall session list --project . --format json`.
A checkout path can also match local sessions under that directory, including nested repositories.
Never fall back to all projects. A global importer needs explicit permission, `--project all`, a global scope check and a separate cursor.

## Read the stream

Parse one UTF-8 JSON object per line. Ignore extra fields.
With `--with-scope` and `--since-cursor`, expect these records in order.

| Record | Count | What to read |
| --- | --- | --- |
| `scope` | One, first | Check `protocol_version`, the effective project and any source, time or role filters before accepting data. |
| `session` | Zero or more | Check `schema_version`. Read `session.id` and the top-level `messages` array in `seq` order. |
| `cursor` | One, last | Check `protocol_version`. Keep `cursor` as a decimal string and pass it back unchanged. |

Here is one page with unrelated fields omitted. The cursor is independent of the message sequence number.

```jsonl
{"record_type":"scope","protocol_version":2,"scope":{"kind":"repository","repository":{"remote":"github.com/acme/widget"},"directory":null}}
{"record_type":"session","schema_version":7,"session":{"id":"s1","source":"codex","source_id":"a","repo_remote":"github.com/acme/widget","topology":{"thread_role":null}},"messages":[{"seq":0,"role":"user","content":"Why batch reads?","timestamp":null}]}
{"record_type":"cursor","protocol_version":2,"cursor":"19"}
```

Each message has a sequence number, a `role` (`user` or `assistant`), `content` and a nullable `timestamp` in Unix milliseconds.
The example keeps primary conversations and unknown roles (`session.topology.thread_role` is null).
Use `--thread-role primary` to exclude unknown roles too.

Only `--with-scope` adds the header. Only `--since-cursor` adds the trailer.
For a one-time snapshot without a cursor, skip sessions with `session.local_only` set to true.
An ordinary `recall import` can drop this flag. Its absence does not grant permission to share a conversation.
The default export includes more than conversation text. Keep the explicit projection above.
Redaction covers detected credentials. Path stripping replaces known paths. Neither flag guarantees anonymity.
Send only approved fields to the destination. Keep raw records, prompts and diagnostics out of logs.

## Save changes without duplicating conversations

### Identify a conversation

Assign an ID to each Recall index you connect to a destination.
Use `(connection_id, session.id)` as the conversation key. The demo has one index and one destination.
Two computers can assign the same `session.source` and `session.source_id` to different conversations.
If your app already captures a source, exclude it from one importer or reconcile the two identities before writing.
Use `--source codex,claude-code` to select specific sources.

### Apply an update

The cursor selects changed sessions. Each record contains the complete selected conversation, including earlier messages.
Replace the copy your importer owns under the same key. For append-only destinations, compare the saved sequence, roles and text first.
If two saved messages match the first two of four, append only the last two.
If the history shrinks or differs, stop and report a conflict. Do not overwrite user edits.

### Recover from a failure

Keep a separate cursor for each connection, set of filters and choice of exported fields.
Use one writer per cursor. Commit all writes and the cursor together if possible.
Otherwise, make writes safe to repeat and save the cursor only after every write succeeds.
On a nonzero exit, malformed stream, missing trailer, unexpected scope or version, discard the page.
On a write failure, retry from the last saved cursor. Never advance from partial output.

### Handle resets and removals

Start at `"0"` when filters change. Time windows select sessions by start time and can miss later edits to old sessions.
After an index rebuild, restore or device change, reconcile existing copies before restarting at `"0"`.
Local IDs and cursors cannot establish identity across indexes.
Incremental export skips retracted sessions and sends no deletion notices.
Absence does not authorize deletion. Provide a separate way to remove copies from your app.
