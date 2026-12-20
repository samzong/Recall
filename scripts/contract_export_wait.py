from contextlib import closing
import hashlib
import json
import sqlite3
import subprocess


def wait(run, selection, expected, changed, *args):
    result = json.loads(run("export", "wait", *selection, "--timeout-ms", "0", *args).stdout)
    assert set(result) == {"wait_version", "status", "changed", "watermark"}, result
    assert result["wait_version"] == 1 and result["status"] == expected, result
    assert result["changed"] == changed and result["watermark"], result
    return result["watermark"]


def check_initial_sync(run):
    selection = ["--project", "/fixture", "--project", "/fixture/rx", "--project", "all"]
    before_sync = wait(run, selection, "initial", [])
    wait(run, selection, "timeout", [], "--after", before_sync)
    run("sync", "--source", "rx-agent", "--project", "all")
    after_sync = wait(run, selection, "changed", [0, 2], "--after", before_sync)
    wait(run, selection, "timeout", [], "--after", after_sync)
    wait(run, selection, "reset", [], "--after", before_sync, "--project", "https://example.org/acme/app")


def check_export_wait(run, binary, env, home, session_id, database):
    selection = ["--project", "https://github.com/recall/contract",
                 "--project", "https://example.org/other/project",
                 "--project", "/fixture", "--project", "/next"]
    original = wait(run, selection, "initial", [])
    with closing(sqlite3.connect(database)) as connection, connection:
        connection.create_function("recall_sha256", 1, lambda value: hashlib.sha256(value.encode()).hexdigest())
        move = "UPDATE sessions SET repo_remote = 'example.org/other/project', directory = '/next/child'"
        connection.execute(move)
        wait(run, selection, "timeout", [], "--after", original)
        connection.rollback()
        wait(run, selection, "timeout", [], "--after", original)
        connection.execute(move)
    moved = wait(run, selection, "changed", [0, 1, 2, 3], "--after", original)
    with subprocess.Popen([binary, "export", "wait", *selection, "--after", moved, "--timeout-ms", "3000"],
                          cwd=home, env=env, stdout=subprocess.PIPE) as pending:
        run("session", "forget", "--id", session_id)
        output, _ = pending.communicate(timeout=10)
        assert pending.returncode == 0 and json.loads(output)["changed"] == [1, 3], output
    with closing(sqlite3.connect(database)) as connection, connection:
        connection.execute("UPDATE export_index SET generation = lower(hex(randomblob(16)))")
    wait(run, selection, "reset", [], "--after", moved)
