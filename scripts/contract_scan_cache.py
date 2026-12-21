import contextlib
import json
import sqlite3


def check_rollback(environment, run):
    home, env, database, _ = environment("scan-cache-rollback")
    codex = home / ".codex"
    env["CODEX_HOME"] = str(codex)
    sessions = codex / "sessions"
    day = sessions / "2026" / "10" / "25"
    day.mkdir(parents=True)
    sync = ("sync", "--source", "codex", "--project", "all")

    def rollout(number):
        source_id = f"019a0000-0000-7000-8000-{number:012d}"
        path = day / f"rollout-2026-10-25T10-00-00-{source_id}.jsonl"
        records = (
            {"type": "session_meta", "payload": {"id": source_id, "cwd": str(home),
                                                 "timestamp": "2026-10-25T10:00:00Z"}},
            {"type": "event_msg", "timestamp": "2026-10-25T10:00:01Z",
             "payload": {"type": "user_message", "message": f"Scan cache {number}"}},
        )
        path.write_text("".join(json.dumps(record) + "\n" for record in records))
        return path, source_id

    def snapshot(connection):
        return {
            "scan_roots": connection.execute("SELECT * FROM scan_roots ORDER BY id").fetchall(),
            "scan_files": connection.execute("SELECT * FROM scan_files ORDER BY 1,2").fetchall(),
            "scan_file_sessions": connection.execute("SELECT * FROM scan_file_sessions ORDER BY 1,2,3").fetchall(),
        }

    def check_cache(connection, expected):
        root, = connection.execute("SELECT id, root_path FROM scan_roots WHERE source='codex'")
        root_id, root_path = root
        assert sessions.samefile(root_path), root
        files = connection.execute("SELECT root_id, rel_or_abs_path, size FROM scan_files").fetchall()
        mappings = connection.execute("SELECT root_id, rel_or_abs_path, source_id FROM scan_file_sessions").fetchall()
        assert len(files) == len(mappings) == len(expected), (files, mappings)
        for path, source_id in expected:
            stored, = [name for key, name, size in files
                       if key == root_id and path.samefile(name) and size == path.stat().st_size]
            assert (root_id, stored, source_id) in mappings, mappings

    first = rollout(1)
    run(env, home, *sync)
    with contextlib.closing(sqlite3.connect(database)) as connection, connection:
        check_cache(connection, [first])
        connection.execute("""
            INSERT INTO scan_roots (source, root_path, device_uuid, root_ino, cache_version,
                                    parser_signature, fsevents_since_id, last_full_scan_ms)
            VALUES ('codex', '/stale-codex-root', '', 0, 1, '', 0, 0)
        """)
        connection.execute("""
            CREATE TRIGGER abort_scan_roots_update BEFORE UPDATE ON scan_roots
            BEGIN SELECT RAISE(ABORT, 'injected scan_roots update failure'); END
        """)
        before = snapshot(connection)

    second = rollout(2)
    failed = run(env, home, *sync, success=False)
    assert not failed.stdout and "injected scan_roots update failure" in failed.stderr, failed
    with contextlib.closing(sqlite3.connect(database)) as connection, connection:
        after = snapshot(connection)
        for table, rows in before.items():
            assert after[table] == rows, (table, rows, after[table])
        connection.execute("DROP TRIGGER abort_scan_roots_update")

    retry = run(env, home, *sync)
    assert "Waiting for another Recall sync" not in retry.stderr, retry
    with contextlib.closing(sqlite3.connect(database)) as connection:
        check_cache(connection, [first, second])
    listed = run(env, home, "session", "list", "--source", "codex", "--project", "all", "--format", "json")
    ids = [session["source_id"] for session in json.loads(listed.stdout)["sessions"]]
    assert sorted(ids) == [first[1], second[1]], ids
    print("PASS: scan_roots update failed, the scan cache rolled back and sync retried without waiting for the lock")
