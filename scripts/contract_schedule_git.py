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
    repository.mkdir()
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
    probe_env = dict(env, PATH=str(fake_bin) + os.pathsep + env["PATH"], RECALL_PROBE_HOME=str(home))
    started = time.monotonic()
    try:
        result = run(probe_env, home, "sync", "--source", "rx-agent", "--project", "all", success=False, timeout=80)
        elapsed = time.monotonic() - started
        assert 60 <= elapsed < 75, elapsed
        assert str(repository) in result.stderr and "Git metadata probe timed out after 60s" in result.stderr, result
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

    label = "io.github.samzong.recall.sync"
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


def check_linux_schedule(binary, environment, run):
    import fcntl

    with open(f"/tmp/recall-systemd-contract-{os.getuid()}.lock", "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        check_linux_schedule_locked(binary, environment, run)


def check_linux_schedule_locked(binary, environment, run):
    import pwd

    unit_stem = "recall-sync"
    timer_name = f"{unit_stem}.timer"
    service_name = f"{unit_stem}.service"
    in_ci = os.environ.get("GITHUB_ACTIONS") == "true"
    systemctl_env = dict(os.environ)
    runtime_dir = f"/run/user/{os.getuid()}"
    if not systemctl_env.get("XDG_RUNTIME_DIR") and (Path(runtime_dir) / "bus").exists():
        systemctl_env["XDG_RUNTIME_DIR"] = runtime_dir

    def systemctl(*args):
        return subprocess.run(
            ["systemctl", "--user", *args],
            env=systemctl_env,
            capture_output=True,
            text=True,
            timeout=30,
        )

    probe = systemctl("show-environment") if shutil.which("systemctl") else None
    if probe is None or probe.returncode != 0:
        if in_ci:
            detail = "systemctl not found" if probe is None else probe.stderr
            raise AssertionError(f"systemd user manager must be active in CI: {detail}")
        for index, arguments in enumerate((("sync", "schedule", "status"),
                                            ("sync", "schedule", "install"),
                                            ("remote", "sync", "schedule", "status"))):
            home, env, database, config = environment(f"schedule-no-systemd-{index}")
            result = run(env, home, *arguments, success=False)
            assert not result.stdout and "systemd" in result.stderr, result
            assert not database.exists() and not (config / "recall").exists(), home
        print("PASS: Linux schedule fails closed when systemd user manager is unavailable")
        return

    manager_env = dict(
        line.split("=", 1) for line in probe.stdout.splitlines() if "=" in line
    )
    real_home = Path(pwd.getpwuid(os.getuid()).pw_dir)
    xdg_config = manager_env.get("XDG_CONFIG_HOME", "")
    if xdg_config and Path(xdg_config).is_absolute():
        unit_dir = Path(xdg_config) / "systemd" / "user"
    elif manager_env.get("HOME") and Path(manager_env["HOME"]).is_absolute():
        unit_dir = Path(manager_env["HOME"]) / ".config" / "systemd" / "user"
    else:
        unit_dir = real_home / ".config" / "systemd" / "user"

    service_path = unit_dir / service_name
    timer_path = unit_dir / timer_name
    initial = systemctl("show", timer_name, "-p", "LoadState", "-p", "ActiveState", "-p", "FragmentPath")
    assert initial.returncode == 0, initial
    props = dict(line.split("=", 1) for line in initial.stdout.splitlines() if "=" in line)
    if service_path.exists() or timer_path.exists() or props.get("ActiveState") == "active":
        existing_service = service_path.read_text(errors="replace") if service_path.exists() else ""
        assert "recall-systemd-" not in existing_service, (
            f"A previous native schedule fixture remains installed at {service_path}. "
            f"Inspect it, then remove it with `systemctl --user disable --now {timer_name}`."
        )
        if in_ci:
            raise AssertionError(f"Unexpected existing systemd schedule in CI: {service_path}; {props}")
        print(f"SKIP: native Linux schedule lifecycle; existing user unit: {service_path}")
        return

    with tempfile.TemporaryDirectory(prefix="recall-systemd-", dir=None) as temp_dir:
        local_binary = Path(temp_dir).resolve() / "bin" / "recall"
        local_binary.parent.mkdir()
        shutil.copy2(binary, local_binary)
        run = partial(run, executable=local_binary)
        home, env, database, _ = environment(Path(temp_dir).resolve() / "home")
        if "XDG_RUNTIME_DIR" in systemctl_env:
            env["XDG_RUNTIME_DIR"] = systemctl_env["XDG_RUNTIME_DIR"]
        sessions = Path(env["RX_HOME"]) / "sessions"
        sessions.mkdir(parents=True)
        source_id = "019a0000-0000-7000-8000-000000000009"
        (sessions / f"{source_id}.jsonl").write_text("\n".join(json.dumps(value) for value in (
            {"v": 1, "type": "session", "id": source_id, "cwd": str(home), "createdAt": "2026-10-25T10:00:00Z"},
            {"type": "message", "message": {"role": "user", "content": "Systemd schedule contract"}},
        )) + "\n")

        result = run(env, home, "sync", "schedule", "status")
        assert f"Not installed: {unit_stem}" in result.stdout and "Loaded: no" in result.stdout, result
        try:
            run(env, home, "sync", "schedule", "install", "--interval", "1h")
            assert service_path.is_file() and timer_path.is_file(), (service_path, timer_path)
            deadline = time.monotonic() + 30
            while True:
                result = run(env, home, "sync", "schedule", "status")
                assert f"Installed: {unit_stem}" in result.stdout and "Loaded: yes" in result.stdout, result
                assert "Interval: 3600s" in result.stdout and "Binary exists: yes" in result.stdout, result
                if "Last exit code: 0\n" in result.stdout:
                    break
                assert time.monotonic() < deadline, result
                time.sleep(0.1)
            assert database.exists(), database
            print(f"PASS: native Linux schedule first sync; unit={service_path}; binary={local_binary}\n{result.stdout.strip()}")
            run(env, home, "sync", "schedule", "install", "--interval", "30m")
            result = run(env, home, "sync", "schedule", "status")
            assert "Interval: 1800s" in result.stdout and "Loaded: yes" in result.stdout, result
        finally:
            run(env, home, "sync", "schedule", "uninstall")
            assert not service_path.exists() and not timer_path.exists(), (service_path, timer_path)
            assert (Path(env["XDG_STATE_HOME"]) / "recall" / "logs").is_dir(), env["XDG_STATE_HOME"]
            active = systemctl("is-active", timer_name)
            assert active.returncode != 0, active
        print(f"PASS: native Linux schedule reloaded at 1800s; uninstalled {unit_stem}; units removed; logs retained")


def check_windows_schedule(binary, run):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        print("SKIP: Windows native schedule lifecycle runs in CI only to protect live KnownFolder recall.db")
        return

    appdata_recall = Path(os.environ["APPDATA"]) / "recall"
    localappdata_recall = Path(os.environ["LOCALAPPDATA"]) / "recall"
    assert not appdata_recall.exists(), appdata_recall
    assert not localappdata_recall.exists(), localappdata_recall

    user_rx = Path(os.environ["USERPROFILE"]) / ".rx"
    seeded_rx = False
    if not user_rx.exists():
        sessions = user_rx / "sessions"
        sessions.mkdir(parents=True)
        source_id = "019a0000-0000-7000-8000-000000000010"
        (sessions / f"{source_id}.jsonl").write_text("\n".join(json.dumps(value) for value in (
            {"v": 1, "type": "session", "id": source_id, "cwd": str(user_rx), "createdAt": "2026-10-25T10:00:00Z"},
            {"type": "message", "message": {"role": "user", "content": "Windows Task Scheduler contract"}},
        )) + "\n", encoding="utf-8")
        seeded_rx = True

    with tempfile.TemporaryDirectory(prefix="recall-winsched-") as temp_dir:
        bin_dir = Path(temp_dir).resolve() / "Recall Bin"
        bin_dir.mkdir(parents=True)
        local_binary = bin_dir / "recall.exe"
        shutil.copy2(binary, local_binary)
        run_win = partial(run, executable=local_binary)
        env = dict(os.environ)
        cwd = Path(temp_dir).resolve()

        try:
            result = run_win(env, cwd, "sync", "schedule", "status")
            assert "Not installed: RecallSync-" in result.stdout and "Loaded: no" in result.stdout, result

            bad = run_win(env, cwd, "sync", "schedule", "install", "--interval", "800h", success=False)
            assert "31 days" in bad.stderr, bad

            run_win(env, cwd, "sync", "schedule", "install", "--interval", "1h")
            deadline = time.monotonic() + 45
            while True:
                result = run_win(env, cwd, "sync", "schedule", "status")
                assert "Installed: RecallSync-" in result.stdout and "Loaded: yes" in result.stdout, result
                assert "Interval: 3600s" in result.stdout and "Binary exists: yes" in result.stdout, result
                if "Last exit code: 0\n" in result.stdout:
                    break
                assert time.monotonic() < deadline, result
                time.sleep(0.25)
            assert (appdata_recall / "recall.db").is_file(), appdata_recall
            print(f"PASS: native Windows schedule first sync; binary={local_binary}\n{result.stdout.strip()}")

            run_win(env, cwd, "sync", "schedule", "install", "--interval", "30m")
            result = run_win(env, cwd, "sync", "schedule", "status")
            assert "Interval: 1800s" in result.stdout and "Loaded: yes" in result.stdout, result
        finally:
            run_win(env, cwd, "sync", "schedule", "uninstall")
            after = run_win(env, cwd, "sync", "schedule", "status")
            assert "Not installed: RecallSync-" in after.stdout and "Loaded: no" in after.stdout, after
            assert (localappdata_recall / "logs").is_dir(), localappdata_recall
            if appdata_recall.exists():
                shutil.rmtree(appdata_recall, ignore_errors=True)
            if localappdata_recall.exists():
                shutil.rmtree(localappdata_recall, ignore_errors=True)
            if seeded_rx and user_rx.exists():
                shutil.rmtree(user_rx, ignore_errors=True)
        print("PASS: native Windows schedule reloaded at 1800s; uninstalled task; logs retained")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: contract_schedule_git.py <recall-binary>")
    from contract_v1_surface import config_root, isolated_env

    binary_path = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="recall-schedule-cli-") as root_dir:
        def environment(name):
            home = Path(name) if isinstance(name, Path) else Path(root_dir) / name
            home.mkdir(parents=True, exist_ok=True)
            env = isolated_env(home, dict(os.environ))
            cfg = config_root(home, env)
            data = Path(env["XDG_DATA_HOME"]) if sys.platform not in ("darwin", "win32") else cfg
            return home, env, data / "recall" / "recall.db", cfg

        check_schedule_git(binary_path, environment)
