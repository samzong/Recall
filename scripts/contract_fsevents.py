import contextlib
import sqlite3
import sys


def check_fsevents(environment, run):
    if sys.platform == "darwin":
        home, env, database, _ = environment("fsevents")
        sessions = home / ".codex" / "sessions"
        sessions.mkdir(parents=True)
        sync = ("sync", "--source", "codex", "--project", "all")
        run(env, home, *sync)
        with contextlib.closing(sqlite3.connect(database)) as connection:
            query = "SELECT last_full_scan_ms FROM scan_roots WHERE source='codex' AND fsevents_since_id > 0"
            first, = connection.execute(query).fetchall()
            run(env, home, *sync)
            assert connection.execute(query).fetchall() == [first], "FSEvents replay fell back to a full scan"
        print("PASS: native FSEvents replay reused the Codex scan cache")
