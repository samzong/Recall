import contextlib
import json
import sqlite3


def remove_short_projection(connection):
    connection.execute('DROP TRIGGER IF EXISTS messages_short_ad')
    tables = connection.execute(
        "SELECT name FROM sqlite_master WHERE type='table' AND rootpage != 0 AND name GLOB 'messages_fts_short*'"
    ).fetchall()
    connection.execute('PRAGMA writable_schema=ON')
    connection.execute("DELETE FROM sqlite_master WHERE name IN ('messages_fts_short','messages_fts_short_next')")
    connection.execute('PRAGMA writable_schema=RESET')
    for (name,) in tables:
        connection.execute('DROP TABLE IF EXISTS "' + name.replace('"', '""') + '"')
    connection.execute("DELETE FROM background_job_state WHERE job='short_index'")

def remove_cold_payload_projection(connection):
    for (name,) in connection.execute(
        "SELECT name FROM sqlite_master WHERE type='trigger' AND (tbl_name='session_event_payloads' OR name IN ('sync_snapshot_session_events_update','session_events_skill_au'))"
    ).fetchall():
        connection.execute('DROP TRIGGER "' + name.replace('"', '""') + '"')
    assert connection.execute('SELECT COUNT(*) FROM session_events').fetchone()[0] == 0
    connection.execute('DROP TABLE session_event_payloads')
    connection.execute('DROP INDEX idx_session_events_inline_payload')
    connection.execute('ALTER TABLE session_events DROP COLUMN payload_state')
    connection.execute("DELETE FROM background_job_state WHERE job='event_payload_compression'")
    connection.execute(
        "CREATE TRIGGER sync_snapshot_session_events_update AFTER UPDATE ON session_events BEGIN "
        "INSERT INTO sync_pending_snapshots VALUES (OLD.session_id) ON CONFLICT DO NOTHING; "
        "INSERT INTO sync_pending_snapshots VALUES (NEW.session_id) ON CONFLICT DO NOTHING; END;"
    )

def remove_post_v34_schema(connection):
    connection.execute('DROP INDEX IF EXISTS idx_session_events_errors')
    connection.execute('DROP INDEX IF EXISTS idx_session_events_tool_call')
    for table, columns in (
        ('session_parent_links', ('parent_action_id',)),
        ('messages', ('response_id', 'model', 'truncated', 'original_bytes', 'is_compaction')),
        ('session_events', ('exit_code', 'started_at', 'ended_at', 'error_message', 'truncated', 'original_bytes')),
    ):
        existing = {row[1] for row in connection.execute(f'PRAGMA table_info({table})')}
        for column in columns:
            if column in existing:
                connection.execute(f'ALTER TABLE {table} DROP COLUMN {column}')
    for name, in connection.execute(
        "SELECT name FROM sqlite_master WHERE type='trigger' AND "
        "(name='invalidate_sync_target' OR name GLOB 'invalidate_snapshot_*' OR name GLOB 'invalidate_event_prefix_*')"
    ).fetchall():
        connection.execute('DROP TRIGGER "' + name.replace('"', '""') + '"')
    connection.execute('DROP TABLE IF EXISTS event_prefixes')
    connection.execute('DROP TABLE IF EXISTS sync_targets')
    connection.execute('DROP TABLE IF EXISTS sync_snapshots')
    connection.execute('DROP TABLE IF EXISTS team_retractions')
    connection.execute('DROP INDEX IF EXISTS idx_session_events_errors')
    connection.execute('DROP INDEX IF EXISTS idx_session_events_tool_call')
    for table, columns in (
        ('session_parent_links', ('parent_action_id',)),
        ('messages', ('response_id', 'model', 'truncated', 'original_bytes', 'is_compaction')),
        ('session_events', ('exit_code', 'started_at', 'ended_at', 'error_message', 'truncated', 'original_bytes')),
    ):
        existing = {row[1] for row in connection.execute(f'PRAGMA table_info({table})')}
        for column in columns:
            if column in existing:
                connection.execute(f'ALTER TABLE {table} DROP COLUMN {column}')
    for name, in connection.execute(
        "SELECT name FROM sqlite_master WHERE type='trigger' AND name GLOB 'export_mark_*'"
    ).fetchall():
        connection.execute('DROP TRIGGER "' + name.replace('"', '""') + '"')
    connection.execute('DROP TABLE IF EXISTS export_marks')
    connection.execute('DROP TRIGGER IF EXISTS export_delete')
    connection.execute('DROP TRIGGER IF EXISTS export_move')
    connection.execute('DROP TABLE IF EXISTS export_removals')
    connection.execute('DROP TABLE IF EXISTS export_index')
    connection.execute('DROP INDEX IF EXISTS idx_ignored_sync_ids_source')
    connection.execute('DROP TABLE IF EXISTS ignored_sync_ids')
    connection.execute('DROP TABLE IF EXISTS ignored_native_sessions')

def remove_team_lineage(connection):
    connection.execute('DROP TRIGGER IF EXISTS sessions_mutation_insert')
    connection.execute('DROP TRIGGER IF EXISTS sessions_mutation_update')
    connection.execute('DROP INDEX IF EXISTS idx_sessions_mutation_seq')
    connection.execute('DROP TABLE IF EXISTS local_counters')
    for name in ('git_branch', 'head_commit', 'team_retracted', 'mutation_seq'):
        connection.execute('ALTER TABLE sessions DROP COLUMN ' + name)

def remove_discovery_cache(connection):
    for name in ("scan_file_sessions", "scan_files", "scan_roots", "remote_journal_outbox", "remote_reader_state", "remote_writer_state"):
        connection.execute("DROP TABLE " + name)

def remove_sync_projection(connection):
    for (name,) in connection.execute(
        "SELECT name FROM sqlite_master WHERE type='trigger' AND name GLOB 'sync_metadata_*'"
    ).fetchall():
        connection.execute('DROP TRIGGER "' + name.replace('"', '""') + '"')
    for name in ('idx_sync_objects_owner', 'idx_sync_objects_left', 'idx_sync_objects_right', 'idx_sync_objects_unprojected', 'idx_sync_revisions_unprojected'):
        connection.execute('DROP INDEX ' + name)
    for name in ('sync_pending_metadata', 'remote_presence', 'remote_outbox'):
        connection.execute('DROP TABLE ' + name)
    for name in ('kind', 'sync_id', 'left_digest', 'right_digest', 'metadata_format'):
        connection.execute('ALTER TABLE sync_objects DROP COLUMN ' + name)
    for name in ('parent', 'parent_sessions_json', 'record_fingerprint', 'source', 'source_id', 'message_count', 'updated_at', 'raw_size', 'payload_state'):
        connection.execute('ALTER TABLE sync_revisions DROP COLUMN ' + name)
    connection.execute("DELETE FROM background_job_state WHERE job='sync_projection'")

def seed_legacy_index(home, env, database, record, run):
    seed = home / "seed.jsonl"
    seed.write_text(json.dumps(record) + "\n")
    run(env, home, "import", str(seed))
    with contextlib.closing(sqlite3.connect(database)) as connection, connection:
        current_version, = connection.execute("PRAGMA user_version").fetchone()
        assert current_version == 44, current_version
        remove_post_v34_schema(connection)
        remove_short_projection(connection)
        remove_discovery_cache(connection)
        remove_sync_projection(connection)
        remove_cold_payload_projection(connection)
        remove_team_lineage(connection)
        connection.execute("ALTER TABLE usage_events DROP COLUMN effort")
        connection.execute("PRAGMA user_version = 23")
    return current_version
