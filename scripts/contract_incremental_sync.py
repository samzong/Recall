import json
import os
import sqlite3
from contextlib import closing


def check_rx_append(database, run, transcript, turns, source_id):
    with closing(sqlite3.connect(database)) as connection, connection:
        def indexed_ids(table):
            return {row[0] for row in connection.execute(f"SELECT id FROM {table}")}

        previous = {table: indexed_ids(table) for table in ("messages", "usage_events", "session_events")}
        assert all(previous.values())
        with transcript.open("ab") as stream:
            stream.writelines(turns[5:])
        modified = 1792922404 if os.name == "posix" else 1792922408
        os.utime(transcript, (modified, modified))
        sync = ("sync", "--source", "rx-agent", "--session", source_id, "--format", "json")
        result = json.loads(run(*sync).stdout)
        assert result["status"] == "updated" and result["message_count"] == 4, result
        for table, ids in previous.items():
            assert ids < indexed_ids(table), f"Appending a turn rewrote or lost existing {table}"
        assert json.loads(run(*sync).stdout)["status"] == "unchanged"
        if os.name == "posix":
            def snapshot_clean():
                return connection.execute(
                    "SELECT clean FROM sync_snapshots WHERE source = 'rx-agent'"
                ).fetchone() == (1,)

            assert not snapshot_clean()
            run("sync", "--source", "rx-agent", "--project", "all")
            assert snapshot_clean()
            updated = transcript.read_bytes()
            transcript.write_bytes(b"".join(turns[:5]))
            os.utime(transcript, (modified, modified))
            run("sync", "--source", "rx-agent", "--project", "all")
            assert len(indexed_ids("messages")) == 2
            transcript.write_bytes(updated)
            os.utime(transcript, (modified, modified))
            run("sync", "--source", "rx-agent", "--project", "all")
            assert len(indexed_ids("messages")) == 4 and snapshot_clean()


def check_codex_edits(home, database, run, source_id):
    root = home / ".codex"
    directory = root / "sessions" / "2026" / "01" / "02"
    directory.mkdir(parents=True, exist_ok=True)
    stamp = "2026-01-02T01:01:01.000Z"
    ids = [source_id[:-1] + suffix for suffix in ("2", "3")]

    def write(session_id, text, segment=""):
        path = directory / f"rollout-2026-01-02T01-01-01-{session_id}{segment}.jsonl"
        meta = {"id": session_id, "cwd": str(home), "timestamp": stamp}
        message = {"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}
        path.write_text("".join(json.dumps({"type": kind, "timestamp": stamp, "payload": payload}) + "\n"
                                for kind, payload in [("session_meta", meta), ("response_item", message)]))
        os.utime(path, (1792922404, 1792922404))

    sync = ("sync", "--source", "codex")
    for session_id in ids:
        write(session_id, "first")
    run(*sync, "--project", "all")
    with closing(sqlite3.connect(root / "state_5.sqlite")) as titles, titles:
        titles.execute("CREATE TABLE threads(id TEXT PRIMARY KEY, name TEXT)")
        titles.execute("INSERT INTO threads VALUES(?, 'renamed')", (ids[0],))

    def update(session_id):
        result = json.loads(run(*sync, "--session", session_id, "--format", "json").stdout)
        assert result["status"] == "updated", result

    update(ids[0])
    for session_id in ids:
        write(session_id, "other")
    for session_id in ids:
        update(session_id)
    run(*sync, "--project", "all")
    write(ids[1], "final")
    run(*sync, "--project", "all")
    with closing(sqlite3.connect(database)) as connection, connection:
        assert connection.execute(
            "SELECT s.custom_title, m.content FROM sessions s JOIN messages m ON s.id=m.session_id "
            "WHERE s.source='codex' ORDER BY s.source_id"
        ).fetchall() == [("renamed", "other"), (None, "final")]
    directory = directory.parent / "03"
    directory.mkdir()
    new_id = source_id[:-1] + "4"
    write(new_id, "new day")
    with (root / "session_index.jsonl").open("a") as titles:
        titles.write(json.dumps({"id": ids[1], "thread_name": "second title"}) + "\n")
    run(*sync, "--project", "all")
    write(ids[0], "continued", "_" + new_id)
    update(ids[0])
    run(*sync, "--project", "all")
    with closing(sqlite3.connect(database)) as connection, connection:
        assert connection.execute(
            "SELECT s.custom_title, m.content FROM sessions s JOIN messages m ON s.id=m.session_id "
            "WHERE s.source='codex' ORDER BY s.source_id,m.seq"
        ).fetchall() == [("renamed", "other"), ("renamed", "continued"), ("second title", "final"), (None, "new day")]
    run(*sync, "--project", "all", "--force")
    result = json.loads(run(*sync, "--session", ids[1], "--format", "json").stdout)
    assert result["status"] == "unchanged", result

    path, = directory.glob(f"*-{new_id}.jsonl")

    def tool_result(index):
        payload = {"type": "function_call_output", "call_id": str(index), "output": f"result {index}"}
        return (json.dumps({"type": "response_item", "timestamp": stamp, "payload": payload}) + "\n").encode()

    def events():
        with closing(sqlite3.connect(database)) as connection, connection:
            return connection.execute(
                "SELECT e.event_seq,e.source_event_id,p.raw_digest FROM session_events e "
                "JOIN session_event_payloads p ON p.event_id=e.id WHERE e.source_id=? ORDER BY e.event_seq",
                (new_id,),
            ).fetchall()

    with path.open("ab") as log:
        log.write(b" " * (1024 * 1024) + b"\n" + tool_result(1))
    update(new_id)
    first = events()
    assert len(first) == 1
    peer, = directory.parent.glob(f"02/*-{ids[1]}.jsonl")
    peer.write_bytes(peer.read_bytes().replace(b"final", b"other"))
    os.utime(peer, (1792922404, 1792922404))
    with path.open("ab") as log:
        log.write(b"\n" + tool_result(2))
    update(new_id)
    second = events()
    assert len(second) == 2 and second[:1] == first
    with closing(sqlite3.connect(database)) as connection, connection:
        assert connection.execute("SELECT clean FROM sync_snapshots WHERE source='codex'").fetchone() == (1,)
    write(source_id[:-1] + "5", "sibling")
    run(*sync, "--project", "all")
    with closing(sqlite3.connect(database)) as connection, connection:
        assert connection.execute(
            "SELECT m.content FROM messages m JOIN sessions s ON m.session_id=s.id "
            "WHERE s.source_id IN (?,?) ORDER BY s.source_id", (ids[1], source_id[:-1] + "5")
        ).fetchall() == [("other",), ("sibling",)]
    path.write_bytes(path.read_bytes().replace(b"result 1", b"edited 1") + tool_result(3))
    update(new_id)
    third = events()
    assert len(third) == 3 and third[0] != first[0] and third[1] == second[1]
    run(*sync, "--project", "all", "--force")
    assert events() == third
