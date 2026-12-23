import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from contract_windows import prepare_profile


BASELINE_PATH = Path(__file__).resolve().with_name("contract_v1_surface.json")
ISOLATED_ADAPTER_ENV_VARS = (
    "AMP_THREADS_DIR", "CHERRY_STUDIO_DATA_DIR", "CLAUDE_CONFIG_DIR", "CLINE_DATA_DIR", "CLINE_DIR",
    "CODEBUDDY_CONFIG_DIR", "CODEX_HOME", "CODEWHALE_HOME", "CODEWHALE_CONFIG_PATH",
    "DEEPSEEK_CONFIG_PATH", "CRUSH_GLOBAL_DATA", "DEVIN_HOME", "DROID_SESSIONS_DIR",
    "DSH_HOME", "FILE_STORE_PATH", "GEMINI_CLI_HOME", "GEMINI_HOME", "GOOSE_PATH_ROOT",
    "GROK_HOME", "GJC_CONFIG_DIR", "GJC_CODING_AGENT_DIR", "PI_CONFIG_DIR", "HERMES_HOME",
    "HERMES_DATA_DIR_SUFFIX", "JUNIE_HOME",
    "KILO_DB", "KIMI_CODE_HOME", "KIMCHI_CODING_AGENT_DIR", "KIRO_DATA_DIR", "KIRO_HOME",
    "MAVIS_DATA_DIR", "MIMOCODE_DB", "MINIMAX_DATA_DIR", "OH_PERSISTENCE_DIR",
    "OPENCLAUDE_CONFIG_DIR", "OPENCLAUDE_PROJECTS_DIR", "OPENHANDS_CONVERSATIONS_DIR",
    "OPENHANDS_PERSISTENCE_DIR", "OPENCODE_SQLITE_DB", "SENPI_CODING_AGENT_DIR",
    "SENPI_CODING_AGENT_SESSION_DIR", "STEP_CODING_AGENT_DIR",
    "STEP_CODING_AGENT_SESSION_DIR", "STEPCODE_CONFIG_DIR", "PI_CODING_AGENT_DIR",
    "PI_CODING_AGENT_SESSION_DIR",
    "PRIME_AGENT_CODING_AGENT_DIR", "PRIME_AGENT_SESSION_DIR",
    "PRIME_AGENT_CODING_AGENT_SESSION_DIR", "QODERCN_CONFIG_DIR", "QODER_CONFIG_DIR",
    "QWEN_HOME", "QWEN_RUNTIME_DIR", "TRAECLI_HOME", "VIBE_HOME", "TRAE_HOME",
    "ZCODE_STORAGE_DIR",
)
COMMAND_RE = re.compile(r"^  ([a-zA-Z0-9][a-zA-Z0-9_-]*)\b(.*)$")
OPTION_LINE_RE = re.compile(r"^ {2,6}(-[a-zA-Z0-9](?:,\s*--[a-zA-Z0-9-]+)?|--[a-zA-Z0-9-]+)(?:\s|<|$)")
ALIAS_RE = re.compile(r"\[aliases:\s*([^\]]+)\]")
OPTION_TOKEN_RE = re.compile(r"--[a-z0-9-]+|-[a-zA-Z0-9]")


def isolated_env(home: Path, inherited: dict[str, str]) -> dict[str, str]:
    env = {
        key: value
        for key, value in inherited.items()
        if key not in ISOLATED_ADAPTER_ENV_VARS and not key.startswith("GIT_")
    }
    env.update(
        {
            "HOME": str(home),
            "XDG_DATA_HOME": str(home / "data"),
            "XDG_CONFIG_HOME": str(home / "config"),
            "XDG_CACHE_HOME": str(home / "cache"),
            "XDG_STATE_HOME": str(home / "state"),
            "RX_HOME": str(home / "rx"),
        }
    )
    if sys.platform == "win32":
        env.update({key: os.environ[key] for key in ("APPDATA", "LOCALAPPDATA")})
    return env


def config_root(home: Path, env: dict[str, str]) -> Path:
    if sys.platform == "darwin":
        return home / "Library" / "Application Support"
    if sys.platform == "win32":
        return Path(env["APPDATA"])
    return Path(env["XDG_CONFIG_HOME"])


def contract_environment(home, inherited):
    home.mkdir(parents=True, exist_ok=True)
    env = isolated_env(home, inherited)
    config = config_root(home, env)
    data = config if sys.platform in ("darwin", "win32") else Path(env["XDG_DATA_HOME"])
    if sys.platform == "win32":
        env["CLINE_DIR"] = str(home / ".cline")
    return home, env, data / "recall" / "recall.db", config


def parse_help(text: str) -> dict:
    section = None
    subcommands = []
    aliases = {}
    options = []
    current_command = None
    for line in text.splitlines():
        if line and not line[0].isspace() and line.endswith(":"):
            section = line[:-1]
            current_command = None
            continue
        if section == "Commands":
            match = COMMAND_RE.match(line)
            if match:
                name, rest = match.groups()
                if name == "help" or name.startswith("__"):
                    current_command = None
                    continue
                subcommands.append(name)
                current_command = name
                alias_match = ALIAS_RE.search(rest)
                if alias_match:
                    aliases[name] = sorted(
                        item.strip() for item in alias_match.group(1).split(",") if item.strip()
                    )
            elif current_command is not None and line.startswith("    "):
                alias_match = ALIAS_RE.search(line)
                if alias_match:
                    existing = set(aliases.get(current_command, []))
                    existing.update(
                        item.strip() for item in alias_match.group(1).split(",") if item.strip()
                    )
                    aliases[current_command] = sorted(existing)
        elif section not in (None, "Usage", "Arguments", "Commands"):
            match = OPTION_LINE_RE.match(line)
            if match:
                options.extend(OPTION_TOKEN_RE.findall(match.group(1)))
    return {
        "aliases": dict(sorted(aliases.items())),
        "options": sorted(set(options)),
        "subcommands": sorted(set(subcommands)),
    }


def extract_cli_surface(binary: Path, env: dict[str, str], cwd: Path) -> dict:
    commands = {}

    def walk(path_tokens: tuple[str, ...]) -> None:
        result = subprocess.run(
            [str(binary), *path_tokens, "--help"],
            env=env,
            cwd=cwd,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert result.returncode == 0, (path_tokens, result.returncode, result.stderr)
        parsed = parse_help(result.stdout)
        commands[" ".join(path_tokens)] = parsed
        for subcommand in parsed["subcommands"]:
            walk((*path_tokens, subcommand))

    walk(())
    return dict(sorted(commands.items()))


def build_surface_document(binary: Path, inherited: dict[str, str], root: Path) -> dict:
    cli_home = root / "cli-help"
    cli_home.mkdir(parents=True)
    commands = extract_cli_surface(binary, isolated_env(cli_home, inherited), cli_home)
    with ExitStack() as profile:
        prepare_profile(profile, "config")
        config = check_config_contract(binary, root / "config-probe", inherited)
    return {"commands": commands, "schema": 1, **config}


def assert_subset_surface(baseline: dict, live: dict) -> None:
    assert baseline.get("schema") == 1, baseline
    for section in ("config_keys", "share_config_keys"):
        missing = sorted(set(baseline[section]) - set(live[section]))
        assert not missing, f"missing v1.0 {section}: {missing}"
    assert_cli_surface(baseline, live)


def assert_cli_surface(baseline: dict, live: dict) -> None:
    base_commands = baseline["commands"]
    live_commands = live["commands"]
    for cmd_path, expected in base_commands.items():
        assert cmd_path in live_commands, f"missing v1.0 command: {cmd_path or '<root>'}"
        actual = live_commands[cmd_path]
        missing_subs = sorted(set(expected["subcommands"]) - set(actual["subcommands"]))
        assert not missing_subs, f"missing subcommands for '{cmd_path}': {missing_subs}"
        missing_opts = sorted(set(expected["options"]) - set(actual["options"]))
        assert not missing_opts, f"missing options for '{cmd_path}': {missing_opts}"
        for cmd_name, expected_aliases in expected.get("aliases", {}).items():
            actual_aliases = set(actual.get("aliases", {}).get(cmd_name, []))
            missing_aliases = sorted(set(expected_aliases) - actual_aliases)
            assert not missing_aliases, (
                f"missing aliases for '{cmd_path}' subcommand '{cmd_name}': {missing_aliases}"
            )


def check_config_contract(binary: Path, home: Path, inherited: dict[str, str]) -> dict:
    home.mkdir(parents=True, exist_ok=True)
    env = isolated_env(home, inherited)
    sessions = Path(env["RX_HOME"]) / "sessions"
    sessions.mkdir(parents=True)
    kept_dir = home / "kept-dir"
    excluded_dir = home / "excluded-dir"
    kept_dir.mkdir()
    excluded_dir.mkdir()
    for index, (source_id, directory) in enumerate(
        (
            ("019a0000-0000-7000-8000-000000000011", kept_dir),
            ("019a0000-0000-7000-8000-000000000012", excluded_dir),
        ),
        start=1,
    ):
        lines = [
            {
                "v": 1,
                "type": "session",
                "id": source_id,
                "cwd": str(directory),
                "createdAt": f"2026-10-25T10:0{index}:00Z",
            },
            {"type": "message", "message": {"role": "user", "content": f"Config test {index}"}},
        ]
        (sessions / f"{source_id}.jsonl").write_text(
            "\n".join(json.dumps(item) for item in lines) + "\n",
            encoding="utf-8",
        )

    config_path = config_root(home, env) / "recall" / "config.json"
    config_path.parent.mkdir(parents=True, exist_ok=True)
    publish_dir = home / "pub"
    publish_dir.mkdir()
    config_payload = {
        "disabled_sources": ["rx-agent"],
        "excluded_paths": ["**/excluded-dir"],
        "excluded_remotes": ["example.org/team/*"],
        "share": {
            "project_domain": "recall-contract.pages.dev",
            "project_name": "recall-contract",
            "provider": "cloudflare-pages",
            "publish_dir": str(publish_dir),
        },
        "sync_window": "all",
    }

    def write_config(**overrides) -> None:
        payload = {**config_payload, "semantic_enabled": False, **overrides}
        config_path.write_text(json.dumps(payload), encoding="utf-8")

    def invoke(*arguments: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(binary), *arguments],
            env=env,
            cwd=home,
            capture_output=True,
            text=True,
            timeout=30,
        )

    def run(*arguments: str) -> subprocess.CompletedProcess[str]:
        result = invoke(*arguments)
        assert result.returncode == 0, (arguments, result.returncode, result.stdout, result.stderr)
        return result

    write_config()
    run("sync", "--project", "all")
    info_disabled = json.loads(run("info", "--format", "json").stdout)
    rx_disabled = next(src for src in info_disabled["sources"] if src["id"] == "rx-agent")
    assert rx_disabled["sessions"] == 0, rx_disabled

    write_config(disabled_sources=[])
    run("sync", "--project", "all")
    info_enabled = json.loads(run("info", "--format", "json").stdout)
    rx_enabled = next(src for src in info_enabled["sources"] if src["id"] == "rx-agent")
    assert rx_enabled["sessions"] == 1, rx_enabled
    listed = json.loads(
        run("session", "list", "--source", "rx-agent", "--project", "all", "--format", "json").stdout
    )
    assert len(listed["sessions"]) == 1, listed
    assert listed["sessions"][0]["source_id"] == "019a0000-0000-7000-8000-000000000011", listed
    assert info_enabled["settings"]["time_scope"] == "all", info_enabled
    assert "semantic_enabled" not in info_enabled["settings"], info_enabled
    assert "semantic_queue" not in info_enabled, info_enabled
    share_out = json.loads(run("share", "list", "--format", "json").stdout)
    for key, value in config_payload["share"].items():
        assert share_out[key] == value, (key, share_out)

    write_config(sync_window="week")
    weekly = json.loads(run("info", "--format", "json").stdout)
    assert weekly["settings"]["time_scope"] == "7d", weekly
    write_config(excluded_remotes=False)
    invalid = invoke("info", "--format", "json")
    assert invalid.returncode != 0 and "config.json" in invalid.stderr, invalid

    return {
        "config_keys": sorted(config_payload),
        "share_config_keys": sorted(config_payload["share"]),
    }


def check_v1_surface(binary: Path, root: Path, inherited: dict[str, str]) -> None:
    baseline = json.loads(BASELINE_PATH.read_text(encoding="utf-8"))
    if sys.platform == "win32" and os.environ.get("GITHUB_ACTIONS") != "true":
        root.mkdir(parents=True, exist_ok=True)
        commands = extract_cli_surface(binary, isolated_env(root, inherited), root)
        assert_cli_surface(baseline, {"commands": commands})
        return
    assert_subset_surface(baseline, build_surface_document(binary, inherited, root))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--write-baseline", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve()
    with tempfile.TemporaryDirectory(prefix="recall-v1-surface-") as temp:
        root = Path(temp)
        if args.write_baseline:
            surface = build_surface_document(binary, dict(os.environ), root)
            args.write_baseline.write_text(
                json.dumps(surface, indent=2, sort_keys=True) + "\n",
                encoding="utf-8",
            )
            return 0
        check_v1_surface(binary, root, dict(os.environ))
        print("PASS: v1.0 CLI and configuration surface compatibility")
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
