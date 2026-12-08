import contextlib
import json
import sqlite3


def remove_short_projection(connection):
    connection.execute('DROP TRIGGER messages_short_ad')
    tables = connection.execute(
        "SELECT name FROM sqlite_master WHERE type='table' AND name GLOB 'messages_fts_short_*'"
    ).fetchall()
    connection.execute('PRAGMA writable_schema=ON')
    connection.execute("DELETE FROM sqlite_master WHERE name='messages_fts_short'")
    connection.execute('PRAGMA writable_schema=RESET')
    for (name,) in tables:
        connection.execute('DROP TABLE "' + name.replace('"', '""') + '"')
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

def seed_legacy_index(home, env, database, record, run):
    seed = home / "seed.jsonl"
    seed.write_text(json.dumps(record) + "\n")
    run(env, home, "import", str(seed))
    with contextlib.closing(sqlite3.connect(database)) as connection, connection:
        current_version, = connection.execute("PRAGMA user_version").fetchone()
        assert current_version == 29, current_version
        remove_short_projection(connection)
        remove_cold_payload_projection(connection)
        connection.execute("ALTER TABLE usage_events DROP COLUMN effort")
        connection.execute("PRAGMA user_version = 23")
    return current_version
