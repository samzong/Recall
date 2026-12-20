import ctypes
import os
from pathlib import Path
import shutil
import sys


def known_folder(number, key):
    buffer = ctypes.create_unicode_buffer(260)
    result = ctypes.windll.shell32.SHGetFolderPathW(None, number, None, 0, buffer)
    if result or not buffer.value or not Path(buffer.value).samefile(os.environ[key]):
        raise AssertionError(f"{key} must match the Windows known folder.")
    return Path(buffer.value)


def windows_recall_dirs():
    paths = [known_folder(26, "APPDATA") / "recall", known_folder(28, "LOCALAPPDATA") / "recall"]
    for path in paths:
        if os.path.lexists(path):
            raise AssertionError(f"Use a clean Windows account. Found existing data at {path}")
    return paths


def require_hosted_runner():
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        raise AssertionError("Windows contracts require a GitHub-hosted runner with a clean profile.")


def prepare_profile(cleanup, name):
    if sys.platform != "win32":
        return
    require_hosted_runner()
    cleanup.close()
    roaming, local = windows_recall_dirs()
    paths = [roaming, local]
    if name == "usage-codebuddy":
        paths.append(known_folder(40, "USERPROFILE") / ".codebuddy")
    if name == "usage-cursor":
        paths.append(roaming.parent / "Cursor")
    if name in ("usage-copilot-chat", "usage-roo"):
        paths.append(roaming.parent / "Code")
    for path in paths:
        path.mkdir()
        cleanup.callback(shutil.rmtree, path)
