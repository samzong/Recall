import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import subprocess
import sys
import time

from contract_schedule_git import check_schedule_git


def check_boundaries(binary, root, inherited):
    with isolated_worker_binary(binary, root) as binary:
        check_isolated_boundaries(binary, root, inherited)


@contextlib.contextmanager
def isolated_worker_binary(binary, root):
    if os.name != "posix":
        yield binary
        return
    root.mkdir(parents=True)
    isolated = root / "recall-contract-worker"
    shutil.copy2(binary, isolated)

    def workers():
        result = subprocess.run(["ps", "-axo", "pid=,stat=,args="],
                                capture_output=True, text=True, check=True, timeout=10)
        found = []
        for line in result.stdout.splitlines():
            parts = line.strip().split(None, 2)
            if len(parts) == 3 and not parts[1].startswith("Z") and parts[2] == f"{isolated} __background-worker":
                found.append(int(parts[0]))
        return found

    try:
        yield isolated
    finally:
        stopped = set()
        deadline = time.monotonic() + 10
        while active := workers():
            assert time.monotonic() < deadline, ("Contract workers did not stop", active)
            for pid in active:
                try:
                    os.kill(pid, signal.SIGKILL)
                    stopped.add(pid)
                except ProcessLookupError:
                    pass
            time.sleep(0.05)
        print(f"PASS: isolated contract workers stopped before cleanup: {sorted(stopped)}")


def check_isolated_boundaries(binary, root, inherited):
    def environment(name):
        home = root / name
        home.mkdir(parents=True)
        env = dict(inherited, HOME=str(home), RX_HOME=str(home / "rx"))
        for kind in ("DATA", "CONFIG", "CACHE", "STATE"):
            env[f"XDG_{kind}_HOME"] = str(home / kind.lower())
        support = home / "Library" / "Application Support"
        data = support if sys.platform == "darwin" else home / "data"
        config = support if sys.platform == "darwin" else home / "config"
        return home, env, data / "recall" / "recall.db", config

    check_schedule_git(binary, environment)

    def run(env, home, *arguments, success=True):
        result = subprocess.run([str(binary), *arguments], env=env, cwd=home,
                                capture_output=True, text=True, timeout=30)
        assert (result.returncode == 0) == success, (home.name, arguments, result.returncode, result.stdout, result.stderr)
        return result

    record = {"schema_version": 7, "record_type": "session", "session": {
        "source": "rx-agent", "source_id": "import-contract", "title": "Import boundary",
        "started_at": 1792922400000, "message_count": 1},
        "messages": [{"seq": 0, "role": "user", "content": "Import boundary"}]}
    def seed_legacy(home, env, database):
        seed = home / "seed.jsonl"
        seed.write_text(json.dumps(record) + "\n")
        run(env, home, "import", str(seed))
        with contextlib.closing(sqlite3.connect(database)) as connection, connection:
            current_version, = connection.execute("PRAGMA user_version").fetchone()
            assert current_version == 24, current_version
            connection.execute("ALTER TABLE usage_events DROP COLUMN effort")
            connection.execute("PRAGMA user_version = 23")
        return current_version

    for state in ("missing", "legacy", "legacy-shell", "existing"):
        home, env, database, _ = environment(f"import-{state}")
        source = home / "import.jsonl"
        source.write_text(json.dumps(record) + "\n")
        if state == "legacy":
            seed_legacy(home, env, database)
        elif state == "legacy-shell":
            database.parent.mkdir(parents=True)
            with sqlite3.connect(database) as connection:
                connection.execute("PRAGMA user_version = 23")
        elif state == "existing":
            seed = home / "seed.jsonl"
            seed.write_text(json.dumps(dict(record, session=dict(record["session"], source_id="existing-seed"))) + "\n")
            run(env, home, "import", str(seed))
        before = database.read_bytes() if database.exists() else None
        result = run(env, home, "import", str(source), "--dry-run", success=not state.startswith("legacy"))
        assert (database.read_bytes() if database.exists() else None) == before, (state, "import changed index")
        if state.startswith("legacy"):
            assert "requires_index_upgrade" in result.stderr, result
        else:
            assert "dry-run" in result.stdout and "total 1 | imported 1 | skipped 0" in result.stdout, result

    for state in ("missing", "schema24", "legacy-shell", "legacy-partial", "current-partial", "uninitialized", "future", "corrupt"):
        for configured in (False, True):
            home, env, database, config = environment(f"semantic-{state}-{configured}")
            configuration = config / "recall" / "config.json"
            if configured:
                configuration.parent.mkdir(parents=True)
                configuration.write_text('{"semantic_enabled":false}\n')
            if state in ("legacy-partial", "current-partial"):
                seed_legacy(home, env, database)
                with contextlib.closing(sqlite3.connect(database)) as connection, connection:
                    connection.execute("DROP TABLE background_job_state")
                    if state == "current-partial":
                        connection.execute("ALTER TABLE usage_events ADD COLUMN effort TEXT")
                        connection.execute("PRAGMA user_version = 24")
            elif state != "missing":
                database.parent.mkdir(parents=True, exist_ok=True)
                if state != "corrupt":
                    version = {"schema24": 24, "legacy-shell": 23, "uninitialized": 0, "future": 999}[state]
                    with sqlite3.connect(database) as connection:
                        connection.execute(f"PRAGMA user_version = {version}")
                else:
                    database.write_bytes(b"corrupt recall contract index\x00\xff")
            before = database.read_bytes() if database.exists() else None
            config_before = configuration.read_bytes() if configuration.exists() else None
            for command in (("status",) if state == "missing" else ("status", "enable")):
                result = run(env, home, "semantic", command, success=state == "missing")
                assert (database.read_bytes() if database.exists() else None) == before, (state, command, "semantic changed index")
                assert (configuration.read_bytes() if configuration.exists() else None) == config_before, (state, command, "semantic changed configuration")
                if state == "missing":
                    assert "0 done, 0 pending, 0 failed" in result.stdout, result
                else:
                    assert not result.stdout and result.stderr, result

    for command in ("status", "enable"):
        home, env, database, _ = environment(f"semantic-legacy-{command}")
        current_version = seed_legacy(home, env, database)
        result = run(env, home, "semantic", command)
        assert ("Index queue:" if command == "status" else "Semantic search enabled.") in result.stdout, result
        with sqlite3.connect(database) as connection:
            version, = connection.execute("PRAGMA user_version").fetchone()
            assert version == current_version, (command, "semantic did not upgrade index", version)
            columns = {row[1] for row in connection.execute("PRAGMA table_info(usage_events)")}
            assert "effort" in columns, (command, "semantic skipped migration")
            count, = connection.execute("SELECT COUNT(*) FROM sessions WHERE source_id = 'import-contract'").fetchone()
            assert count == 1, (command, "semantic lost session")
        print(f"PASS: semantic {command} upgraded initialized schema 23 to {current_version}; session preserved")

    home, env, _, _ = environment("git-hook")
    repositories = [home / name for name in ("session-repo", "hook-repo")]
    for repository in repositories:
        subprocess.run(["git", "init", "-q", str(repository)], env=env, check=True, capture_output=True)
        subprocess.run(["git", "-C", str(repository), "remote", "add", "origin",
                        f"https://github.com/contract/{repository.name}.git"], env=env, check=True, capture_output=True)
    sessions = Path(env["RX_HOME"]) / "sessions"
    sessions.mkdir(parents=True)
    source_id = "019a0000-0000-7000-8000-000000000002"
    (sessions / f"{source_id}.jsonl").write_text("\n".join(json.dumps(value) for value in (
        {"v": 1, "type": "session", "id": source_id, "cwd": str(repositories[0]), "createdAt": "2026-10-25T10:00:00Z"},
        {"type": "message", "message": {"role": "user", "content": "Git hook identity contract"}},
    )) + "\n")
    hook = repositories[1] / ".git" / "hooks" / "pre-commit"
    hook.write_text('#!/bin/sh\nexec "$RECALL_CONTRACT_BINARY" sync --source rx-agent --project all\n')
    hook.chmod(0o755)
    env.update(RECALL_CONTRACT_BINARY=str(binary), GIT_DIR=str(repositories[1] / ".git"),
               GIT_WORK_TREE=str(repositories[1]), GIT_INDEX_FILE=str(home / "hook-index"),
               GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="url.https://hijacked.invalid/.insteadOf",
               GIT_CONFIG_VALUE_0="https://github.com/", GIT_AUTHOR_NAME="Contract", GIT_COMMITTER_NAME="Contract",
               GIT_AUTHOR_EMAIL="contract@example.invalid", GIT_COMMITTER_EMAIL="contract@example.invalid")
    commit = subprocess.run(["git", "-C", str(repositories[1]), "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-m", "Contract"],
                            env=env, capture_output=True, text=True, timeout=30)
    assert commit.returncode == 0, commit
    listed = json.loads(run(env, home, "session", "list", "--source", "rx-agent", "--project", "all", "--format", "json").stdout)
    assert len(listed["sessions"]) == 1, listed
    session = listed["sessions"][0]
    assert session["source_id"] == source_id and session["repo_remote"] == "github.com/contract/session-repo", session

    for source in ("codebuddy", "cursor", "copilot-chat", "cline", "roo", "amp"):
        home, env, _, config = environment(f"usage-{source}")
        maximum = 2**63 - 1
        cases = [("valid", 11, 11), ("fractional", 1.5, 0), ("negative", -1, 0),
                 ("out-of-range", 2**63, 0), ("huge", 1e100, 0), ("maximum", maximum, maximum)]
        if source == "codebuddy":
            transcripts = home / ".codebuddy" / "projects" / "contract"
            transcripts.mkdir(parents=True)
            for name, value, _ in cases:
                (transcripts / f"{name}.jsonl").write_text(json.dumps({
                    "type": "message", "role": "assistant", "content": "Native usage contract",
                    "timestamp": 1792922400000, "providerData": {"model": "contract", "usage": {"inputTokens": value}}}) + "\n")
            overflow_record = {"id": "overflow-event", "type": "model-usage", "timestamp": 1792922400000,
                               "providerData": {"model": "contract", "usage": {"inputTokens": maximum, "outputTokens": 1,
                               "inputTokensDetails": [{"cached_tokens": maximum}, {"cached_tokens": maximum}]}}}
            (transcripts / "overflow.jsonl").write_text((json.dumps(overflow_record) + "\n") * 2)
        elif source == "cursor":
            native = config / "Cursor" / "User" / "globalStorage" / "state.vscdb"
            native.parent.mkdir(parents=True)
            with sqlite3.connect(native) as connection:
                connection.executescript("CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT); CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value TEXT);")
                for name, value, _ in cases:
                    data = {"contextTokensUsed": value, "modelConfig": {"modelName": "contract"}}
                    connection.execute("INSERT INTO cursorDiskKV VALUES (?, ?)", (f"composerData:{name}", json.dumps(data)))
                    bubble = {"fullConversationHeadersOnly": [{"bubbleId": "usage", "type": 2}],
                              "conversationMap": {"usage": {"text": "Native usage contract", "tokenCount": {"inputTokens": value}}}}
                    connection.execute("INSERT INTO cursorDiskKV VALUES (?, ?)", (f"composerData:{name}-bubble", json.dumps(bubble)))
                connection.execute("INSERT INTO cursorDiskKV VALUES (?, ?)", ("composerData:overflow", json.dumps({
                    "promptTokenBreakdown": {"totalUsedTokens": maximum, "categories": [
                        {"id": "conversation", "estimatedTokens": maximum},
                        {"id": "conversation", "estimatedTokens": maximum}]}})))
        elif source == "copilot-chat":
            chats = config / "Code" / "User" / "globalStorage" / "emptyWindowChatSessions"
            chats.mkdir(parents=True)
            for name, value, _ in cases:
                (chats / f"{name}.json").write_text(json.dumps({
                    "responderUsername": "GitHub Copilot",
                    "requests": [{"requestId": "r1", "modelId": "copilot/gpt-4.1", "promptTokens": value,
                                  "message": {"text": "hi"}, "response": [{"value": "Native usage contract"}]}]}))
            (chats / "overflow.json").write_text(json.dumps({
                "responderUsername": "GitHub Copilot",
                "requests": [{"requestId": "r1", "modelId": "copilot/gpt-4.1", "promptTokens": 0,
                              "message": {"text": "hi"}, "response": [{"value": "Native usage contract"}],
                              "result": {"metadata": {"toolCallRounds": [
                                  {"thinking": {"tokens": maximum}}, {"thinking": {"tokens": maximum}}]}}}]}))
        elif source == "cline":
            sessions_dir = home / ".cline" / "data" / "sessions"
            for name, value, _ in cases:
                sdir = sessions_dir / name
                sdir.mkdir(parents=True)
                (sdir / f"{name}.messages.json").write_text(json.dumps({"messages": [{
                    "id": "m1", "role": "assistant", "ts": 1792922400000,
                    "content": [{"type": "text", "text": "Native usage contract"}],
                    "metrics": {"inputTokens": value}}]}))
            odir = sessions_dir / "overflow"
            odir.mkdir(parents=True)
            (odir / "overflow.messages.json").write_text(json.dumps({"messages": [{
                "id": "m1", "role": "assistant", "ts": 1792922400000,
                "content": [{"type": "text", "text": "Native usage contract"}],
                "metrics": {"inputTokens": maximum, "cacheReadTokens": maximum}}]}))
        elif source == "roo":
            tasks = config / "Code" / "User" / "globalStorage" / "rooveterinaryinc.roo-cline" / "tasks"
            for name, value, _ in cases:
                tdir = tasks / name
                tdir.mkdir(parents=True)
                (tdir / "ui_messages.json").write_text(json.dumps([
                    {"type": "say", "say": "text", "ts": 1792922399000, "text": "Native usage contract"},
                    {"type": "say", "say": "api_req_started", "ts": 1792922400000, "text": json.dumps({"tokensIn": value})}]))
            odir = tasks / "overflow"
            odir.mkdir(parents=True)
            (odir / "ui_messages.json").write_text(json.dumps([
                {"type": "say", "say": "text", "ts": 1792922399000, "text": "Native usage contract"},
                {"type": "say", "say": "api_req_started", "ts": 1792922400000,
                 "text": json.dumps({"tokensIn": maximum, "cacheReads": maximum})}]))
        else:
            threads = Path(env["XDG_DATA_HOME"]) / "amp" / "threads"
            threads.mkdir(parents=True)
            for name, value, _ in cases:
                (threads / f"{name}.json").write_text(json.dumps({
                    "id": name, "messages": [{"role": "assistant", "messageId": 1,
                    "content": [{"type": "text", "text": "Native usage contract"}], "usage": {"inputTokens": value}}]}))
            (threads / "overflow.json").write_text(json.dumps({
                "id": "overflow", "messages": [{"role": "assistant", "messageId": 1,
                "content": [{"type": "text", "text": "Native usage contract"}],
                "usage": {"inputTokens": 0, "cacheReadInputTokens": maximum}}]}))
        run(env, home, "sync", "--source", source, "--project", "all")
        records = [json.loads(line) for line in run(env, home, "export", "--source", source, "--project", "all").stdout.splitlines()]
        events = {record["session"]["source_id"]: record["usage_events"] for record in records}
        for name, _, expected in cases:
            for suffix in (("", "-bubble") if source == "cursor" else ("",)):
                usage = events.get(name + suffix, [])
                assert len(usage) == (1 if expected else 0), (source, name + suffix, usage)
                if expected:
                    assert usage[0]["input_tokens"] == expected, (source, name + suffix, usage)
        overflow, = events["overflow"]
        if source == "copilot-chat":
            assert overflow["reasoning_tokens"] == maximum and overflow["input_tokens"] == 0, overflow
        else:
            assert overflow["cache_read_tokens"] == maximum and overflow["input_tokens"] == 0, overflow
        report = json.loads(run(env, home, "usage", "--source", source, "--json").stdout)
        assert report["summary"]["tokens"]["total_tokens"] == maximum, (source, report)
