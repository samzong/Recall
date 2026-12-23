from functools import partial
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time

from contract_schedule_platforms import check_linux_schedule, check_windows_schedule


def assert_process_gone(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return
    raise AssertionError(f"Process {pid} still exists")


def check_schedule_git(binary, environment):
    def run(env, home, *arguments, success=True, timeout=30, executable=binary):
        result = subprocess.run([str(executable), *arguments], env=env, cwd=home,
                                capture_output=True, text=True, timeout=timeout)
        assert (result.returncode == 0) == success, (arguments, result.returncode, result.stdout, result.stderr)
        return result

    if sys.platform == "darwin":
        check_macos_schedule(binary, environment, run)
    elif sys.platform == "linux":
        check_linux_schedule(binary, environment, run)
    elif sys.platform == "win32":
        check_windows_schedule(binary, run)
    else:
        for index, arguments in enumerate((("sync", "schedule", "status"),
                                            ("sync", "schedule", "install"),
                                            ("remote", "sync", "schedule", "status"))):
            home, env, database, config = environment(f"schedule-unsupported-{index}")
            result = run(env, home, *arguments, success=False)
            assert not result.stdout and "not supported yet on" in result.stderr, result
            assert not database.exists() and not (config / "recall").exists(), home
            assert not list(home.rglob("*.plist")), home
        print("PASS: unsupported schedule CLI rejected without index or configuration writes")

    if os.name != "posix":
        return
    home, env, database, _ = environment("git-timeout")
    repository = home / "repository"
    subprocess.run(["git", "init", "--quiet", str(repository)], check=True, env=env)
    sessions = Path(env["RX_HOME"]) / "sessions"
    sessions.mkdir(parents=True)
    source_id = "019a0000-0000-7000-8000-000000000003"
    (sessions / f"{source_id}.jsonl").write_text("\n".join(json.dumps(value) for value in (
        {"v": 1, "type": "session", "id": source_id, "cwd": str(repository), "createdAt": "2026-10-25T10:00:00Z"},
        {"type": "message", "message": {"role": "user", "content": "Git timeout boundary"}},
    )) + "\n")
    fake_bin = home / "bin"
    fake_bin.mkdir()
    fake_git = fake_bin / "git"
    fake_git.write_text('#!/bin/sh\necho $$ > "$RECALL_PROBE_HOME/parent.pid"\nsleep 120 &\necho $! > "$RECALL_PROBE_HOME/child.pid"\nwait\n')
    fake_git.chmod(0o755)
    probe_env = dict(
        env,
        PATH=str(fake_bin) + os.pathsep + env["PATH"],
        RECALL_PROBE_HOME=str(home),
        RECALL_GIT_PROBE_TIMEOUT_SECS="2",
    )
    started = time.monotonic()
    try:
        result = run(probe_env, home, "sync", "--source", "rx-agent", "--project", "all", success=False, timeout=20)
        elapsed = time.monotonic() - started
        assert 1.5 <= elapsed < 15, elapsed
        assert str(repository) in result.stderr and "Git metadata probe timed out after 2s" in result.stderr, result
        pids = [int((home / name).read_text()) for name in ("parent.pid", "child.pid")]
        deadline = time.monotonic() + 5
        for pid in pids:
            while True:
                try:
                    assert_process_gone(pid)
                    break
                except AssertionError:
                    if time.monotonic() >= deadline:
                        raise
                    time.sleep(0.05)
        print(f"PASS: Git timeout {elapsed:.2f}s; directory={repository}; parent PID={pids[0]} and child PID={pids[1]} gone")
    finally:
        for name in ("parent.pid", "child.pid"):
            path = home / name
            if path.exists():
                try:
                    os.kill(int(path.read_text()), signal.SIGKILL)
                except ProcessLookupError:
                    pass
        fake_git.unlink()
    run(env, home, "sync", "--source", "rx-agent", "--project", "all")
    with sqlite3.connect(database) as connection:
        count, = connection.execute("SELECT COUNT(*) FROM sessions WHERE source_id = ?", (source_id,)).fetchone()
        assert count == 1, count
    print("PASS: Git timeout released sync lock; retry indexed the session in the same HOME")


def check_macos_schedule(binary, environment, run):
    import fcntl

    with open(f"/tmp/recall-launchd-contract-{os.getuid()}.lock", "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        check_macos_schedule_locked(binary, environment, run)


def check_macos_schedule_locked(binary, environment, run):
    import pwd

    label = "io.github.recall-org.recall.sync"
    real_home = Path(pwd.getpwuid(os.getuid()).pw_dir)
    real_plist = real_home / "Library/LaunchAgents" / f"{label}.plist"
    target = f"gui/{os.getuid()}/{label}"

    def loaded():
        return subprocess.run(["/bin/launchctl", "print", target], capture_output=True, text=True, timeout=30)

    initial = loaded()
    assert initial.returncode in (0, 113), initial
    if initial.returncode == 0:
        job_path = next((line.strip().removeprefix("path = ") for line in initial.stdout.splitlines()
                         if line.strip().startswith("path = ")), "")
        assert not any(part.startswith("recall-launchd-") for part in Path(job_path).parts), (
            f"A previous native schedule fixture remains loaded from {job_path}. "
            f"Inspect it, then remove it with /bin/launchctl bootout {target} before retrying."
        )
    if real_plist.exists() or real_plist.is_symlink() or initial.returncode == 0:
        if os.environ.get("GITHUB_ACTIONS") == "true":
            raise AssertionError(f"Existing launchd job or plist in CI: {target}, {real_plist}")
        print(f"SKIP: native schedule lifecycle; existing user job or plist: {target}; {real_plist}")
        return
    with tempfile.TemporaryDirectory(prefix="recall-launchd-", dir=None) as temp_dir:
        local_binary = Path(temp_dir).resolve() / "bin" / "recall"
        local_binary.parent.mkdir()
        shutil.copy2(binary, local_binary)
        binary = local_binary
        run = partial(run, executable=local_binary)
        home, env, _, _ = environment(Path(temp_dir).resolve() / "home")
        plist = home / "Library/LaunchAgents" / f"{label}.plist"

        def definition():
            result = subprocess.run(["/usr/bin/plutil", "-convert", "json", "-o", "-", str(plist)],
                                    capture_output=True, text=True, check=True, timeout=30)
            return json.loads(result.stdout)

        result = run(env, home, "sync", "schedule", "status")
        assert f"Not installed: {label}" in result.stdout and "Loaded: no" in result.stdout, result
        try:
            run(env, home, "sync", "schedule", "install", "--interval", "1h")
            value = definition()
            assert Path(value["ProgramArguments"][0]).is_absolute(), value
            assert Path(value["ProgramArguments"][0]) == binary, value
            assert value["EnvironmentVariables"]["HOME"] == str(home), value
            assert value["StartInterval"] == 3600, value
            deadline = time.monotonic() + 30
            while True:
                result = run(env, home, "sync", "schedule", "status")
                assert f"Installed: {label}" in result.stdout and "Loaded: yes" in result.stdout, result
                assert "Last exit code:" in result.stdout and "Binary exists: yes" in result.stdout, result
                if "Last exit code: 0\n" in result.stdout:
                    break
                assert time.monotonic() < deadline, result
                time.sleep(0.1)
            job = loaded()
            assert job.returncode == 0 and f"path = {plist}" in job.stdout, job
            print(f"PASS: native schedule first sync; plist={plist}; binary={binary}; HOME={home}\n{result.stdout.strip()}")
            run(env, home, "sync", "schedule", "install", "--interval", "30m")
            assert definition()["StartInterval"] == 1800
            result = run(env, home, "sync", "schedule", "status")
            assert "Interval: 1800s" in result.stdout and "Loaded: yes" in result.stdout, result
        finally:
            run(env, home, "sync", "schedule", "uninstall")
            assert not plist.exists(), plist
            assert (home / "Library/Logs/recall").is_dir(), home
            result = loaded()
            assert result.returncode == 113, result
            assert not real_plist.exists(), real_plist
        print(f"PASS: native schedule reloaded at 1800s; uninstalled {target}; plist removed; logs retained")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: contract_schedule_git.py <recall-binary>")
    from contract_v1_surface import contract_environment

    binary_path = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="recall-schedule-cli-") as root_dir:
        def environment(name):
            home = Path(name) if isinstance(name, Path) else Path(root_dir) / name
            return contract_environment(home, os.environ)

        check_schedule_git(binary_path, environment)
