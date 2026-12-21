from functools import partial
import json
import os
from pathlib import Path
import shutil
from contextlib import closing
import sqlite3
import subprocess
import tempfile
import time

from contract_windows import known_folder, require_hosted_runner, windows_recall_dirs


def _resolve_linux_unit_dir(systemctl, real_home):
    unit_path_res = systemctl("show", "-p", "UnitPath", "--value")
    unit_path = unit_path_res.stdout.strip() if unit_path_res.returncode == 0 else ""
    probe = systemctl("show-environment")
    manager_env = {}
    if probe.returncode == 0:
        for line in probe.stdout.splitlines():
            if "=" in line:
                key, value = line.split("=", 1)
                if value.startswith("$'") and value.endswith("'"):
                    value = value[2:-1]
                elif len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
                    value = value[1:-1]
                manager_env[key] = value
    xdg_config = manager_env.get("XDG_CONFIG_HOME", "")
    if xdg_config and Path(xdg_config).is_absolute():
        from_env = Path(xdg_config) / "systemd" / "user"
    elif manager_env.get("HOME") and Path(manager_env["HOME"]).is_absolute():
        from_env = Path(manager_env["HOME"]) / ".config" / "systemd" / "user"
    else:
        from_env = real_home / ".config" / "systemd" / "user"
    from_passwd = real_home / ".config" / "systemd" / "user"
    if unit_path:
        for candidate in (from_env, from_passwd):
            text = str(candidate)
            if f" {text} " in f" {unit_path} ":
                return candidate
        for token in unit_path.split():
            if (
                token.startswith("/")
                and token.endswith("/systemd/user")
                and not token.startswith(("/run/", "/etc/", "/usr/", "/lib/"))
            ):
                return Path(token)
    return from_env


def check_linux_schedule(binary, environment, run):
    import fcntl

    with open(f"/tmp/recall-systemd-contract-{os.getuid()}.lock", "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        check_linux_schedule_locked(binary, environment, run)


def check_linux_rollback(run, home, env, binary, service, timer, systemctl, in_ci):
    original = service.read_bytes(), timer.read_bytes()
    update = dict(env, XDG_STATE_HOME=str(home / "new-state"))
    install = ("sync", "schedule", "install", "--interval", "45m")

    def restored(scenario):
        assert service.read_bytes() == original[0], service
        assert timer.read_bytes() == original[1], timer
        status = run(env, home, "sync", "schedule", "status")
        assert {"Installed: recall-sync", "Loaded: yes", "Interval: 3600s"} <= set(status.stdout.splitlines()), status
        loaded = systemctl("show", timer.name, "-p", "TimersMonotonic", "--value")
        assert loaded.returncode == 0 and "OnUnitActiveUSec=1h " in loaded.stdout, loaded
        print(f"PASS: native Linux {scenario} restored both units and kept the 3600s timer active")

    trace = home / "rename.log"
    if shutil.which("strace"):
        result = run(update, home, "-o", str(trace), "-s", "4096", "-e", "trace=renameat",
                     "-e", "inject=renameat:error=EIO:when=2", str(binary), *install,
                     executable="strace", success=False)
        calls = [line for line in trace.read_text().splitlines() if line.startswith("renameat(")]
        assert len(calls) >= 2 and service.name in calls[0] and calls[0].endswith("= 0"), calls
        assert timer.name in calls[1] and "EIO" in calls[1] and "INJECTED" in calls[1], calls
        assert f"cannot write {timer}" in result.stderr, result
        restored("failed second replacement")
    elif in_ci:
        raise AssertionError("The Linux rollback contract requires strace")
    else:
        print("SKIP: failed second replacement requires strace")

    wrapper = home / "systemctl"
    wrapper.write_text("""#!/bin/sh
if [ "$1" = --user ] && [ "$2" = daemon-reload ] && [ ! -e "$HOME/reloaded" ]; then
    touch "$HOME/reloaded" || exit 1
    grep -Fq "$XDG_STATE_HOME/" "$SERVICE" && grep -Fxq OnActiveSec=2700s "$TIMER" || exit 1
    if [ "$FAULT" = reload ]; then
        echo "rejected test reload" >&2
        exit 1
    fi
    "$SYSTEMCTL" "$@" || exit 1
    touch "$HOME/validated"
    exit $?
fi
if [ "$2" = show ] && [ "$3" = recall-sync.timer ] && [ -e "$HOME/validated" ]; then
    echo LoadState=bad-setting
    exit 0
fi
exec "$SYSTEMCTL" "$@"
""")
    wrapper.chmod(0o700)
    for fault, message in (("reload", "rejected test reload"), ("validation", "LoadState=bad-setting")):
        probe = dict(update, PATH=f"{home}:{env['PATH']}", SYSTEMCTL=shutil.which("systemctl"),
                     FAULT=fault, SERVICE=str(service), TIMER=str(timer))
        result = run(probe, home, *install, success=False)
        assert message in result.stderr, result
        (home / "reloaded").unlink()
        restored(f"rejected {fault}")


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

    real_home = Path(pwd.getpwuid(os.getuid()).pw_dir)
    unit_dir = _resolve_linux_unit_dir(systemctl, real_home)
    service_path = unit_dir / service_name
    timer_path = unit_dir / timer_name
    for unit in (service_path, timer_path):
        initial = systemctl("show", unit.name, "-p", "LoadState", "-p", "ActiveState")
        assert initial.returncode == 0, initial
        props = dict(line.split("=", 1) for line in initial.stdout.splitlines() if "=" in line)
        if (not os.path.lexists(unit) and props.get("LoadState") == "not-found"
                and props.get("ActiveState") == "inactive"):
            continue
        if unit == service_path and unit.is_file() and not unit.is_symlink():
            assert "recall-systemd-" not in unit.read_text(errors="replace"), (
                f"A previous native schedule fixture remains installed at {unit}. "
                f"Inspect it, then remove it with `systemctl --user disable --now {timer_name}`."
            )
        if in_ci:
            raise AssertionError(f"Unexpected existing systemd schedule in CI: {unit}; {props}")
        print(f"SKIP: native Linux schedule lifecycle; existing user unit: {unit}")
        return

    with tempfile.TemporaryDirectory(prefix="recall-systemd-", dir=None) as temp_dir:
        local_binary = Path(temp_dir).resolve() / "bin" / "recall"
        local_binary.parent.mkdir()
        shutil.copy2(binary, local_binary)
        run = partial(run, executable=local_binary)
        home, env, database, _ = environment(Path(temp_dir).resolve() / "home")
        if "XDG_RUNTIME_DIR" in systemctl_env:
            env["XDG_RUNTIME_DIR"] = systemctl_env["XDG_RUNTIME_DIR"]
        sessions = home / ".rx" / "sessions"
        sessions.mkdir(parents=True)
        source_id = "019a0000-0000-7000-8000-000000000009"
        (sessions / f"{source_id}.jsonl").write_text("\n".join(json.dumps(value) for value in (
            {"v": 1, "type": "session", "id": source_id, "cwd": str(home), "createdAt": "2026-10-25T10:00:00Z"},
            {"type": "message", "message": {"role": "user", "content": "Systemd schedule contract"}},
        )) + "\n")

        result = run(env, home, "sync", "schedule", "status")
        assert f"Not installed: {unit_stem}" in result.stdout and "Loaded: no" in result.stdout, result
        assert {f"Service: {service_path}", f"Timer: {timer_path}"} <= set(result.stdout.splitlines()), result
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
            with closing(sqlite3.connect(database)) as connection:
                count, = connection.execute(
                    "SELECT COUNT(*) FROM sessions WHERE source_id = ?",
                    (source_id,),
                ).fetchone()
                assert count == 1, count
            print(f"PASS: native Linux schedule first sync; unit={service_path}; binary={local_binary}; indexed={count}\n{result.stdout.strip()}")
            check_linux_rollback(run, home, env, local_binary, service_path, timer_path, systemctl, in_ci)
            run(env, home, "sync", "schedule", "install", "--interval", "30m")
            result = run(env, home, "sync", "schedule", "status")
            assert "Interval: 1800s" in result.stdout and "Loaded: yes" in result.stdout, result
        finally:
            run(env, home, "sync", "schedule", "uninstall")
            assert not service_path.exists() and not timer_path.exists(), (service_path, timer_path)
            assert (Path(env["XDG_STATE_HOME"]) / "recall" / "logs").is_dir(), env["XDG_STATE_HOME"]
            active = systemctl("is-active", timer_name)
            assert active.returncode != 0 and active.stdout.strip() == "inactive", active
        print(f"PASS: native Linux schedule reloaded at 1800s; uninstalled {unit_stem}; units removed; logs retained")


def check_windows_schedule(binary, run):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        print("SKIP: Windows native schedule lifecycle runs in CI only to protect live KnownFolder recall.db")
        return

    require_hosted_runner()
    appdata_recall, localappdata_recall = windows_recall_dirs()
    user_rx = known_folder(40, "USERPROFILE") / ".rx"
    source_id = "019a0000-0000-7000-8000-000000000010"
    if os.path.lexists(user_rx):
        raise AssertionError(f"Existing rx data in CI: {user_rx}")
    sessions = user_rx / "sessions"
    sessions.mkdir(parents=True)
    (sessions / f"{source_id}.jsonl").write_text("\n".join(json.dumps(value) for value in (
        {"v": 1, "type": "session", "id": source_id, "cwd": str(user_rx), "createdAt": "2026-10-25T10:00:00Z"},
        {"type": "message", "message": {"role": "user", "content": "Windows Task Scheduler contract"}},
    )) + "\n", encoding="utf-8")

    with tempfile.TemporaryDirectory(prefix="recall-winsched-") as temp_dir:
        bin_dir = Path(temp_dir).resolve() / "Recall Bin Café"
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
        except Exception:
            if user_rx.exists():
                shutil.rmtree(user_rx, ignore_errors=True)
            raise

        try:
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
            database = appdata_recall / "recall.db"
            assert database.is_file(), appdata_recall
            with closing(sqlite3.connect(database)) as connection:
                count, = connection.execute(
                    "SELECT COUNT(*) FROM sessions WHERE source_id = ?",
                    (source_id,),
                ).fetchone()
                assert count == 1, count
            print(f"PASS: native Windows schedule first sync; binary={local_binary}; indexed={count}\n{result.stdout.strip()}")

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
            if user_rx.exists():
                shutil.rmtree(user_rx, ignore_errors=True)
        print("PASS: native Windows schedule reloaded at 1800s; uninstalled task; logs retained")
