import json
import os
import re
import sqlite3
import subprocess
import tempfile
import threading
from contextlib import closing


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
    binary = (os.environ if env is None else env).get("RECALL_BIN", "recall")
    result = subprocess.run(
        [binary, "export", "--project", "https://" + remote,
         "--changes", cursor, "--limit", "50"],
        env=env, capture_output=True, check=True)
    head, *events, tail = map(json.loads, result.stdout.splitlines())
    stream = head["stream_id"]
    if (head["record_type"] != "scope" or head["include"] is not None
            or not re.fullmatch("[0-9a-f]{32}", head["index_id"])
            or head["filter_event_files_to_project"] is not False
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
    if row and not events:
        return events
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


class Watch:
    def __init__(self):
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._wake = threading.Event()
        self._child = None

    def wake(self):
        with self._lock:
            self._wake.set()
            if self._child is not None:
                self._child.terminate()

    def stop(self):
        self._stop.set()
        self.wake()

    def _wait(self, remote, mark, interval, env):
        binary = (os.environ if env is None else env).get("RECALL_BIN", "recall")
        args = [binary, "export", "wait", "--project", "https://" + remote]
        if mark:
            args.extend(["--after", mark, "--timeout-ms", str(min(300000, int(interval * 1000)))])
        with self._lock:
            if self._wake.is_set() or self._stop.is_set():
                return mark
            self._child = child = subprocess.Popen(args, env=env, stdout=subprocess.PIPE)
        try:
            output, _ = child.communicate()
        finally:
            with self._lock:
                self._child = None
        if self._wake.is_set():
            return mark
        if child.returncode:
            raise subprocess.CalledProcessError(child.returncode, args)
        result = json.loads(output)
        if (result["wait_version"] != 1 or not result["watermark"]
                or result["status"] not in (("changed", "timeout", "reset") if mark else ("initial",))
                or result["changed"] != ([0] if result["status"] == "changed" else [])):
            raise ValueError("Unexpected wait result")
        return result["watermark"]

    def run(self, path, connection, remote, interval=60, env=None):
        if interval < 0.001:
            raise ValueError("Use a wait interval of at least one millisecond")
        with closing(destination(path)) as db:
            mark = None
            while not self._stop.is_set():
                self._wake.clear()
                if not mark:
                    mark = self._wait(remote, None, interval, env)
                    if not mark:
                        continue
                while not self._stop.is_set() and sync_page(db, connection, remote, env):
                    pass
                mark = self._wait(remote, mark, interval, env)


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

    binary = os.environ.get("RECALL_BIN", "recall")
    with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
        left, right = [{"PATH": os.environ["PATH"], "RECALL_BIN": binary,
                        "HOME": h, "XDG_DATA_HOME": h}
                       for h in (a, b)]
        for env in (left, right):
            subprocess.run([binary, "import", "-"], input=json.dumps(sample).encode(),
                           env=env, capture_output=True, check=True)
        first = step("first", "left", left)[0]
        with db:
            db.execute("DELETE FROM progress")
        step("retry", "left", left)
        second = step("replica", "right", right)[0]
        for action, event, connection, env in (("retract", first, "left", left),
                                                ("forget", second, "right", right)):
            subprocess.run([binary, "session", action, "--id", event["copy_id"]],
                           env=env, capture_output=True, check=True)
            step(action, connection, env)
        step("idle", "right", right)


if __name__ == "__main__":
    demo()
