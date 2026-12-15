use std::collections::HashSet;
use std::fs;
use std::path::Path;

use crate::adapters::antigravity::{self, AntigravityAdapter};
use crate::adapters::claude_code::{self, SessionRoot};
use crate::adapters::droid;
use crate::adapters::gemini;
use crate::adapters::opencode;
use crate::adapters::pi_session::{self, Format};
use crate::adapters::{AdapterSyncContext, ReconcilePlan};
use crate::db::store::Store;
use crate::types::Session;

fn seed_session(store: &Store, source: &str, source_id: &str, path: Option<&Path>) {
    let mut session = Session {
        source: source.to_string(),
        source_id: source_id.to_string(),
        source_file_path: path.and_then(|p| p.to_str()).map(str::to_string),
        ..crate::types::test_support::session(&format!("{source}-{source_id}"))
    };
    session.updated_at = Some(1_796_000_000_000);
    store.insert_session(&session).unwrap();
}

fn live_set(plan: Option<ReconcilePlan>) -> HashSet<String> {
    match plan {
        Some(ReconcilePlan::CompleteLiveSet(live)) => live,
        other => panic!("expected CompleteLiveSet, got {other:?}"),
    }
}

#[test]
fn claude_code_reconcile_tracks_live_and_fails_closed_on_missing_or_unreadable_roots() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("projects/-tmp-reconcile");
    fs::create_dir_all(&project).unwrap();
    let keep = project.join("keep-id.jsonl");
    let gone = project.join("gone-id.jsonl");
    let body = r#"{"type":"user","timestamp":"2026-10-01T00:00:00Z","message":{"role":"user","content":"hello"}}"#;
    fs::write(&keep, format!("{body}\n")).unwrap();
    fs::write(&gone, format!("{body}\n")).unwrap();

    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "claude-code", "keep-id", Some(&keep));
    seed_session(&store, "claude-code", "gone-id", Some(&gone));
    fs::remove_file(&gone).unwrap();

    for force in [false, true] {
        let ctx = AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap();
        let output = claude_code::scan_roots_for_sync_output(
            &[SessionRoot::ConfigDir(dir.path().to_path_buf())],
            &[],
            &ctx,
            Some(i64::MAX),
            true,
            force,
            "claude-code",
        )
        .unwrap();
        let live = live_set(output.reconcile);
        assert!(live.contains("keep-id"));
        assert!(!live.contains("gone-id"));
    }

    let ctx = AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap();
    let missing_out = claude_code::scan_roots_for_sync_output(
        &[],
        &[dir.path().to_path_buf()],
        &ctx,
        None,
        true,
        false,
        "claude-code",
    )
    .unwrap();
    assert!(matches!(missing_out.reconcile, Some(ReconcilePlan::UnavailableInventory(_))));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let blocked = dir.path().join("projects/-tmp-blocked");
        fs::create_dir_all(&blocked).unwrap();
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
        let ctx = AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap();
        let partial = claude_code::scan_roots_for_sync_output(
            &[SessionRoot::ConfigDir(dir.path().to_path_buf())],
            &[],
            &ctx,
            None,
            true,
            false,
            "claude-code",
        )
        .unwrap();
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(partial.reconcile, Some(ReconcilePlan::PartialInventory(_))));
    }
}

#[test]
fn opencode_reconcile_tracks_live_rows_and_fails_closed_when_db_missing() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("opencode.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT, time_created INTEGER, time_updated INTEGER, title TEXT);
         CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, data TEXT);
         INSERT INTO session VALUES ('oc-keep', '/tmp/p', 1796000000000, 1796000001000, 'Keep');
         INSERT INTO message VALUES ('m1', 'oc-keep', 1796000000000, '{\"role\":\"user\"}');
         INSERT INTO part VALUES ('p1', 'm1', '{\"type\":\"text\",\"text\":\"hello\"}');",
    )
    .unwrap();
    drop(conn);

    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "opencode", "oc-keep", Some(&db_path));
    seed_session(&store, "opencode", "oc-gone", Some(&db_path));

    for force in [false, true] {
        let conn = opencode::open_readonly(&db_path).unwrap();
        let ctx = AdapterSyncContext::from_store_for_test(&store, "opencode").unwrap();
        let output = opencode::scan_for_sync_output_with_options(
            conn,
            &ctx,
            Some(i64::MAX),
            true,
            force,
            opencode::ScanOptions::OPENCODE_NATIVE,
        )
        .unwrap();
        let live = live_set(output.reconcile);
        assert!(live.contains("oc-keep"));
        assert!(!live.contains("oc-gone"));
    }

    let ctx = AdapterSyncContext::from_store_for_test(&store, "opencode").unwrap();
    let missing = opencode::scan_for_sync_output_with_options(
        None,
        &ctx,
        None,
        true,
        false,
        opencode::ScanOptions::OPENCODE_NATIVE,
    )
    .unwrap();
    assert!(matches!(missing.reconcile, Some(ReconcilePlan::UnavailableInventory(_))));
}

#[test]
fn pi_reconcile_preserves_header_id_mismatch_and_prunes_deleted_files() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("--tmp-proj--");
    fs::create_dir_all(&project).unwrap();
    let renamed = project.join("renamed-alias.jsonl");
    let gone = project.join("2026-10-01_11111111-1111-4111-8111-111111111111.jsonl");
    fs::write(
        &renamed,
        "{\"type\":\"session\",\"id\":\"real-header-id\",\"timestamp\":\"2026-10-01T00:00:00Z\"}\n\
         {\"type\":\"message\",\"timestamp\":\"2026-10-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
    )
    .unwrap();
    fs::write(&gone, "{\"type\":\"session\",\"id\":\"11111111-1111-4111-8111-111111111111\"}\n")
        .unwrap();

    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "pi", "real-header-id", Some(&renamed));
    seed_session(&store, "pi", "11111111-1111-4111-8111-111111111111", Some(&gone));
    fs::remove_file(&gone).unwrap();

    let ctx = AdapterSyncContext::from_store_for_test(&store, "pi").unwrap();
    let output = pi_session::scan_for_sync_output(
        &[dir.path().to_path_buf()],
        &[],
        &ctx,
        Some(i64::MAX),
        true,
        false,
        Format::Pi,
    )
    .unwrap();
    let live = live_set(output.reconcile);
    assert!(live.contains("real-header-id"));
    assert!(!live.contains("11111111-1111-4111-8111-111111111111"));

    let unavailable = pi_session::scan_for_sync_output(
        &[],
        &[dir.path().to_path_buf()],
        &ctx,
        None,
        true,
        false,
        Format::Pi,
    )
    .unwrap();
    assert!(matches!(unavailable.reconcile, Some(ReconcilePlan::UnavailableInventory(_))));
}

#[test]
fn droid_gemini_and_antigravity_reconcile_deleted_sessions() {
    let dir = tempfile::tempdir().unwrap();

    let droid_dir = dir.path().join("droid/proj");
    fs::create_dir_all(&droid_dir).unwrap();
    let d_keep = droid_dir.join("22222222-2222-4222-8222-222222222222.jsonl");
    let d_gone = droid_dir.join("33333333-3333-4333-8333-333333333333.jsonl");
    fs::write(
        &d_keep,
        "{\"type\":\"session_start\",\"id\":\"22222222-2222-4222-8222-222222222222\",\"cwd\":\"/tmp/d\"}\n\
         {\"type\":\"message\",\"timestamp\":\"2026-10-01T00:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
    )
    .unwrap();
    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "droid", "22222222-2222-4222-8222-222222222222", Some(&d_keep));
    seed_session(&store, "droid", "33333333-3333-4333-8333-333333333333", Some(&d_gone));
    let ctx = AdapterSyncContext::from_store_for_test(&store, "droid").unwrap();
    let d_live = live_set(
        droid::scan_droid_for_sync_output(
            &dir.path().join("droid"),
            &ctx,
            Some(i64::MAX),
            true,
            false,
        )
        .unwrap()
        .reconcile,
    );
    assert!(d_live.contains("22222222-2222-4222-8222-222222222222"));
    assert!(!d_live.contains("33333333-3333-4333-8333-333333333333"));

    let gemini_chats = dir.path().join("gemini/hash/chats");
    fs::create_dir_all(&gemini_chats).unwrap();
    let g_keep = gemini_chats.join("session-1.json");
    let g_broken = gemini_chats.join("session-broken.json");
    let g_gone = gemini_chats.join("session-2.json");
    fs::write(
        &g_keep,
        r#"{"sessionId":"gem-keep","messages":[{"type":"user","content":"hi","timestamp":"2026-10-01T00:00:00Z"}]}"#,
    )
    .unwrap();
    fs::write(&g_broken, "{not-finished-writing").unwrap();
    seed_session(&store, "gemini-cli", "gem-keep", Some(&g_keep));
    seed_session(&store, "gemini-cli", "gem-broken", Some(&g_broken));
    seed_session(&store, "gemini-cli", "gem-gone", Some(&g_gone));
    let ctx = AdapterSyncContext::from_store_for_test(&store, "gemini-cli").unwrap();
    let g_live = live_set(
        gemini::scan_gemini_for_sync_output(
            &dir.path().join("gemini"),
            &ctx,
            Some(i64::MAX),
            true,
            false,
        )
        .unwrap()
        .reconcile,
    );
    assert!(g_live.contains("gem-keep"));
    assert!(g_live.contains("gem-broken"));
    assert!(!g_live.contains("gem-gone"));

    let agy_root = dir.path().join("antigravity-cli");
    let keep_id = "44444444-4444-4444-8444-444444444444";
    let gone_id = "55555555-5555-4555-8555-555555555555";
    let agy_logs = agy_root.join("brain").join(keep_id).join(".system_generated/logs");
    fs::create_dir_all(&agy_logs).unwrap();
    let agy_transcript = agy_logs.join("transcript.jsonl");
    fs::write(
        &agy_transcript,
        "{\"type\":\"user_input\",\"timestamp\":\"2026-10-01T00:00:00Z\",\"text\":\"hello\"}\n",
    )
    .unwrap();
    let gone_transcript =
        agy_root.join("brain").join(gone_id).join(".system_generated/logs/transcript.jsonl");
    seed_session(&store, "antigravity-cli", keep_id, Some(&agy_transcript));
    seed_session(&store, "antigravity-cli", gone_id, Some(&gone_transcript));
    let ctx = AdapterSyncContext::from_store_for_test(&store, "antigravity-cli").unwrap();
    let a_live = live_set(
        antigravity::scan_roots_for_sync_output(
            &[agy_root],
            &[],
            AntigravityAdapter::Cli,
            &ctx,
            Some(i64::MAX),
            true,
            false,
        )
        .unwrap()
        .reconcile,
    );
    assert!(a_live.contains(keep_id));
    assert!(!a_live.contains(gone_id));
}
