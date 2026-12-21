import contextlib
import json
import sqlite3
import sys
import time


def check_fsevents(environment, run):
    if sys.platform != "darwin":
        return

    home, env, database, _ = environment("fsevents")
    sessions = home / ".codex" / "sessions"
    sessions.mkdir(parents=True)
    sync = ("sync", "--source", "codex", "--project", "all")
    run(env, home, *sync)
    with contextlib.closing(sqlite3.connect(database)) as connection:
        def scan_state():
            row, = connection.execute(
                "SELECT last_full_scan_ms, fsevents_since_id FROM scan_roots WHERE source='codex'"
            )
            return row

        first, barrier = scan_state()
        assert first > 0 and barrier > 0, (first, barrier)
        run(env, home, *sync)
        unchanged, previous = scan_state()
        assert unchanged == first, "FSEvents replay fell back to a full scan"

        source_id = "019a4c01-e8f4-7270-bdab-7f19273b2501"
        rollout = sessions / f"rollout-2026-04-13T10-00-00-{source_id}.jsonl"
        records = [
            {"type": "session_meta", "payload": {
                "id": source_id, "timestamp": "2026-04-13T10:00:00Z", "cwd": str(home)}},
            {"type": "event_msg", "timestamp": "2026-04-13T10:00:01Z",
             "payload": {"type": "user_message", "message": "Check incremental sync"}},
        ]
        rollout.write_text("".join(json.dumps(record) + "\n" for record in records), encoding="utf-8")
        deadline = time.monotonic() + 5
        while True:
            run(env, home, *sync)
            current, cursor = scan_state()
            assert current == first, "The new rollout triggered a full scan"
            indexed = connection.execute(
                "SELECT source_id FROM sessions WHERE source='codex'"
            ).fetchall()
            if indexed == [(source_id,)] and cursor > previous:
                break
            assert time.monotonic() < deadline, (rollout, indexed, previous, cursor)
            time.sleep(0.05)
    print("PASS: FSEvents replay reused the scan cache and indexed a new Codex session")
