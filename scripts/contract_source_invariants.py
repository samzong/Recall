from pathlib import Path
import re
import tomllib

from contract_v1_surface import ISOLATED_ADAPTER_ENV_VARS


STANDARD_ENV_VARS = {
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "PATH",
    "RX_HOME",
}

ENV_VAR_CALL_RE = re.compile(r'env::(?:var|var_os)\(\s*"([A-Z0-9_]+)"\s*\)')


ADAPTER_HELPER_MODULES = {
    "events",
    "file_scan",
    "invocation_probe",
    "json_util",
    "paths",
    "pi_session",
    "raw_session",
    "sync_context",
    "sync_state",
    "usage",
}

ALLOWED_CRATE_ROOT_PUB = {
    "pub mod bench_api;",
    "pub fn init()",
    "pub fn run()",
}

STORE_FORBIDDEN_TABLES = {
    "message_store": {"usage_events", "usage_session_state", "session_events", "event_files"},
    "usage_store": {"messages", "messages_fts", "messages_fts_trigram"},
    "event_store": {"messages", "usage_events", "usage_rollups"},
    "project_store": {"messages", "usage_events", "session_events"},
    "topology_store": {"messages", "usage_events", "session_events"},
}

SQL_TABLE_RE = re.compile(r"\b(?:FROM|INTO|UPDATE|JOIN|DELETE\s+FROM)\s+([a-z_]+)\b")


def strip_cfg_test_blocks(source: str) -> str:
    lines = source.splitlines()
    out = []
    i = 0
    while i < len(lines):
        stripped = lines[i].strip()
        if stripped == "#[cfg(test)]":
            i += 1
            depth = 0
            saw_brace = False
            while i < len(lines):
                line = lines[i]
                opens = line.count("{")
                closes = line.count("}")
                if opens > 0:
                    saw_brace = True
                depth += opens - closes
                i += 1
                if saw_brace and depth <= 0:
                    break
                if not saw_brace and line.strip().endswith(";"):
                    break
            continue
        out.append(lines[i])
        i += 1
    return "\n".join(out)


def is_test_source(path: Path) -> bool:
    name = path.name
    return (
        name == "tests.rs"
        or name.endswith("_tests.rs")
        or "tests" in path.parts
    )


def check_repo_layout(root: Path) -> None:
    root_test_rs = sorted((root / "tests").glob("*.rs"))
    assert not root_test_rs, (
        "core integration tests belong in src/integration/, not root tests/*.rs",
        [str(p.relative_to(root)) for p in root_test_rs],
    )

    fixture_dbs = sorted(
        p
        for ext in ("*.db", "*.sqlite", "*.sqlite3")
        for p in (root / "tests" / "fixtures").rglob(ext)
    )
    assert not fixture_dbs, (
        "do not add SQLite fixture databases under tests/fixtures/",
        [str(p.relative_to(root)) for p in fixture_dbs],
    )

    claude_md = root / "CLAUDE.md"
    assert claude_md.is_symlink() and str(claude_md.readlink()) == "AGENTS.md", (
        "CLAUDE.md must remain a symlink to AGENTS.md",
        claude_md.is_symlink(),
    )


def check_cargo_and_crate_boundary(root: Path) -> None:
    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    assert cargo["package"].get("publish") is False, "Cargo.toml package.publish must stay false"
    assert cargo["workspace"].get("members") == ["."], (
        "do not add extension or extra workspace members to core Cargo.toml",
        cargo["workspace"].get("members"),
    )

    lib_src = strip_cfg_test_blocks((root / "src" / "lib.rs").read_text(encoding="utf-8"))
    for line in lib_src.splitlines():
        stripped = line.strip()
        if not stripped.startswith("pub "):
            continue
        assert any(stripped.startswith(prefix) for prefix in ALLOWED_CRATE_ROOT_PUB), (
            f"unexpected public crate-root item in src/lib.rs: {stripped}"
        )

    bench_src = strip_cfg_test_blocks((root / "src" / "bench_api.rs").read_text(encoding="utf-8"))
    assert "Store::open(" not in bench_src and "dirs::data_dir" not in bench_src, (
        "src/bench_api.rs must not open the live user index; use Store::open_in_memory() or temp dirs"
    )


def check_adapter_invariants(root: Path) -> None:
    adapters_dir = root / "src" / "adapters"
    mod_src = strip_cfg_test_blocks((adapters_dir / "mod.rs").read_text(encoding="utf-8"))
    declared_mods = set(re.findall(r"pub\(crate\)\s+mod\s+([a-z0-9_]+);", mod_src))
    adapter_mods = declared_mods - ADAPTER_HELPER_MODULES
    all_adapters_block = mod_src.split("fn all_adapters()", 1)[1].split("}", 1)[0]
    registered_mods = set(re.findall(r"Box::new\(([a-z0-9_]+)::", all_adapters_block))
    unregistered = sorted(adapter_mods - registered_mods)
    assert not unregistered, f"adapter modules not registered in all_adapters(): {unregistered}"

    assert "SQLITE_OPEN_READ_ONLY" in mod_src, "open_readonly_sqlite must use SQLITE_OPEN_READ_ONLY"

    allowed_env_vars = set(ISOLATED_ADAPTER_ENV_VARS) | STANDARD_ENV_VARS
    unisolated_env_vars = {}
    for path in sorted(adapters_dir.rglob("*.rs")):
        if is_test_source(path):
            continue
        rel = path.relative_to(root)
        code = strip_cfg_test_blocks(path.read_text(encoding="utf-8"))
        if rel != Path("src/adapters/mod.rs"):
            assert "Connection::open(" not in code and "Connection::open_with_flags(" not in code, (
                f"{rel}: external SQLite databases must open via open_readonly_sqlite()"
            )
        if rel != Path("src/adapters/sync_context.rs"):
            assert not re.search(r"\bStore\b", code), (
                f"{rel}: adapters must not access or mutate Store directly"
            )
        for env_name in ENV_VAR_CALL_RE.findall(code):
            if env_name not in allowed_env_vars:
                unisolated_env_vars.setdefault(env_name, []).append(str(rel))
    assert not unisolated_env_vars, (
        "adapter env vars missing from ISOLATED_ADAPTER_ENV_VARS in scripts/contract_v1_surface.py",
        unisolated_env_vars,
    )


def check_tui_invariants(root: Path) -> None:
    ui_dir = root / "src" / "tui" / "ui"
    for path in sorted(ui_dir.rglob("*.rs")):
        if is_test_source(path):
            continue
        rel = path.relative_to(root)
        code = strip_cfg_test_blocks(path.read_text(encoding="utf-8"))
        assert "&mut App" not in code, f"{rel}: UI render functions must take &App, not &mut App"
        assert "crossterm::event" not in code, f"{rel}: input handling belongs in src/tui/event.rs, not ui/"

    for rel_str in ("src/tui/event.rs", "src/tui/runner.rs"):
        path = root / rel_str
        code = strip_cfg_test_blocks(path.read_text(encoding="utf-8"))
        assert not re.search(r"\.recv\(", code), (
            f"{rel_str}: never block the TUI event loop with .recv(); use .try_recv()"
        )


def check_db_invariants(root: Path) -> None:
    schema_src = strip_cfg_test_blocks((root / "src" / "db" / "schema.rs").read_text(encoding="utf-8"))
    ver_match = re.search(r"pub\(crate\)\s+const\s+SCHEMA_VERSION:\s*i64\s*=\s*(\d+);", schema_src)
    assert ver_match, "SCHEMA_VERSION constant missing in src/db/schema.rs"
    schema_version = int(ver_match.group(1))
    init_block = schema_src.split("pub(crate) fn init(", 1)[1].split("Ok(())", 1)[0]
    for version in range(1, schema_version + 1):
        if version == 12:
            continue
        assert f"migrate_v{version}(" in init_block, (
            f"src/db/schema.rs init() is missing migrate_v{version}()"
        )

    db_dir = root / "src" / "db"
    for store_name, forbidden in STORE_FORBIDDEN_TABLES.items():
        targets = []
        single = db_dir / f"{store_name}.rs"
        if single.is_file():
            targets.append(single)
        subdir = db_dir / store_name
        if subdir.is_dir():
            targets.extend(sorted(subdir.rglob("*.rs")))
        for path in targets:
            if is_test_source(path):
                continue
            code = strip_cfg_test_blocks(path.read_text(encoding="utf-8"))
            used_tables = set(SQL_TABLE_RE.findall(code))
            overlap = sorted(used_tables & forbidden)
            assert not overlap, (
                f"{path.relative_to(root)} touches foreign domain tables: {overlap}"
            )

    for path in sorted(db_dir.rglob("*.rs")):
        if is_test_source(path):
            continue
        rel_parts = path.relative_to(db_dir).parts
        is_store_module = any(part.endswith("_store") or part.endswith("_store.rs") for part in rel_parts)
        if not is_store_module:
            continue
        code = strip_cfg_test_blocks(path.read_text(encoding="utf-8"))
        assert not re.search(r"\bSearchEngine\b", code), (
            f"{path.relative_to(root)}: store modules must not depend on SearchEngine"
        )


def check_source_invariants(root: Path) -> None:
    check_repo_layout(root)
    check_cargo_and_crate_boundary(root)
    check_adapter_invariants(root)
    check_tui_invariants(root)
    check_db_invariants(root)
