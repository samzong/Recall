import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

from contract_schedule_git import assert_process_gone


WORKER = """#!{python}
import fcntl
import os
from pathlib import Path
import sys
import time

if sys.argv[1] == "--recall-extension-manifest":
    print({manifest!r})
elif sys.argv[1] == "--recall-service-run":
    launch = Path(sys.argv[2])
    lock = (launch.parent / "worker.lock").open("a")
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    if not (launch / "stop").exists():
        (launch / "pid").write_text(str(os.getpid()))
        os.replace(launch / "pid", launch / "ready")
        while not (launch / "stop").exists():
            time.sleep(0.05)
else:
    print({version!r})
"""


def check_services(binary, environment):
    if sys.platform not in ("darwin", "linux"):
        return
    if sys.platform == "linux" and not os.environ.get("CI"):
        if not shutil.which("systemctl") or subprocess.call(
            ["systemctl", "--user", "show-environment"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
        ):
            return
    with tempfile.TemporaryDirectory(prefix="recall-services-") as temp:
        base = Path(temp).resolve()
        home, env, database, _ = environment(base / "home")
        recall = shutil.copy2(binary, base / "recall")
        root = database.parent / "extensions"
        service = root / "services" / "sample"

        def run(*args, success=True):
            result = subprocess.run([recall, *args], env=env, cwd=home, text=True,
                                    capture_output=True, timeout=60)
            assert (result.returncode == 0) == success, (args, result.stdout, result.stderr)
            return result.stdout.strip()

        def install(version, protocol=1):
            manifest = dict(name="sample", version=version, min_recall="1.0.0", protocol=1)
            if protocol:
                manifest["service_version"] = protocol
            shebang = (
                sys.executable
                if sys.executable and len(sys.executable) < 120 and " " not in sys.executable
                else "/usr/bin/env python3"
            )
            worker = home / "recall-sample"
            worker.write_text(
                WORKER.format(
                    python=shebang,
                    manifest=json.dumps(manifest),
                    version=version,
                )
            )
            archive = home / "sample.tar.gz"
            with tarfile.open(archive, "w:gz") as package:
                package.add(worker, arcname=worker.name)
            run("ext", "install", "sample", "--from-archive", archive, success=protocol != 2)

        def status(action, expected):
            row = run("services", action, "sample").splitlines()[-1].split()
            assert row[:-1] == ["sample", run("sample", "version"), *expected.split()], row
            return row[-1]

        install("1.0.0")
        try:
            assert status("info", "no stopped") == "-"
            first = status("start", "yes ready")
            install("1.1.0", 2)
            assert status("start", "yes ready") == first
            ready = next(service.glob("*/ready"))
            ready.write_text("0")
            status("info", "yes starting")
            ready.write_text(first)
            install("1.1.0")
            second = status("info", "yes ready")
            assert_process_gone(int(first))
            assert run("sample", "version") == "1.1.0"
            status("stop", "no stopped")
            assert_process_gone(int(second))
            third = status("restart", "yes ready")
            install("1.2.0", None)
            assert_process_gone(int(third))
            assert "sample" not in run("services", "list")
            print(f"PASS: {recall} service lifecycle in {root}, worker PIDs {first}, {second}, {third}")
        finally:
            run("ext", "remove", "sample")
