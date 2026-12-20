use std::collections::HashSet;
use std::fs;
use std::path::Path;

use crate::adapters::antigravity::{self, AntigravityAdapter};
use crate::adapters::claude_code::{self, SessionRoot};
use crate::adapters::droid;
use crate::adapters::gemini;
use crate::adapters::opencode;
use crate::adapters::pi_session::{self, Format};
use crate::adapters::{AdapterSyncContext, ReconcilePlan, ScanSettings};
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
            ScanSettings { since_ts: Some(i64::MAX), include_events: true, force },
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
        ScanSettings { since_ts: None, include_events: true, force: false },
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
            ScanSettings { since_ts: None, include_events: true, force: false },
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
    let custom_db_path = dir.path().join("opencode-custom.db");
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
    seed_session(&store, "opencode", "oc-custom", Some(&custom_db_path));
    let mut imported = Session {
        source: "opencode".to_string(),
        source_id: "oc-imported".to_string(),
        source_file_path: db_path.to_str().map(str::to_string),
        is_import: true,
        ..crate::types::test_support::session("opencode-oc-imported")
    };
    imported.updated_at = Some(1_796_000_000_000);
    store.insert_session(&imported).unwrap();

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
        assert_eq!(
            output.reconcile,
            Some(ReconcilePlan::ExactTombstones(HashSet::from(["oc-gone".to_string()])))
        );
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
        Vec::new(),
        &ctx,
        ScanSettings { since_ts: Some(i64::MAX), include_events: true, force: false },
        Format::Pi,
    )
    .unwrap();
    let live = live_set(output.reconcile);
    assert!(live.contains("real-header-id"));
    assert!(!live.contains("11111111-1111-4111-8111-111111111111"));

    let unavailable = pi_session::scan_for_sync_output(
        &[],
        &[dir.path().to_path_buf()],
        Vec::new(),
        &ctx,
        ScanSettings { since_ts: None, include_events: true, force: false },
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

#[test]
fn unscanned_roots_and_fail_closed_subroots_preserve_live_sessions() {
    let dir = tempfile::tempdir().unwrap();

    let active_root = dir.path().join("pi-active");
    let other_root = dir.path().join("pi-project-other");
    fs::create_dir_all(active_root.join("--tmp-a--")).unwrap();
    fs::create_dir_all(other_root.join("--tmp-b--")).unwrap();
    let active_keep = active_root.join("--tmp-a--/keep.jsonl");
    let active_gone = active_root.join("--tmp-a--/gone.jsonl");
    let other_live = other_root.join("--tmp-b--/outside.jsonl");
    let pi_body = "{\"type\":\"session\",\"id\":\"s\",\"timestamp\":\"2026-10-01T00:00:00Z\"}\n\
                   {\"type\":\"message\",\"timestamp\":\"2026-10-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n";
    fs::write(&active_keep, pi_body).unwrap();
    fs::write(&other_live, pi_body).unwrap();

    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "pi", "keep", Some(&active_keep));
    seed_session(&store, "pi", "gone", Some(&active_gone));
    seed_session(&store, "pi", "outside", Some(&other_live));

    let ctx = AdapterSyncContext::from_store_for_test(&store, "pi").unwrap();
    let pi_live = live_set(
        pi_session::scan_for_sync_output(
            &[active_root],
            &[],
            Vec::new(),
            &ctx,
            ScanSettings { since_ts: Some(i64::MAX), include_events: true, force: false },
            Format::Pi,
        )
        .unwrap()
        .reconcile,
    );
    assert!(pi_live.contains("keep"));
    assert!(pi_live.contains("outside"));
    assert!(!pi_live.contains("gone"));

    let agy_missing_brain = dir.path().join("agy-no-brain");
    fs::create_dir_all(&agy_missing_brain).unwrap();
    let agy_id = "77777777-7777-4777-8777-777777777777";
    let agy_prev = agy_missing_brain
        .join("brain")
        .join(agy_id)
        .join(".system_generated/logs/transcript.jsonl");
    seed_session(&store, "antigravity-cli", agy_id, Some(&agy_prev));
    let ctx = AdapterSyncContext::from_store_for_test(&store, "antigravity-cli").unwrap();
    let agy_out = antigravity::scan_roots_for_sync_output(
        &[agy_missing_brain],
        &[],
        AntigravityAdapter::Cli,
        &ctx,
        None,
        true,
        false,
    )
    .unwrap();
    assert!(matches!(agy_out.reconcile, Some(ReconcilePlan::PartialInventory(_))));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let agy_perm_root = dir.path().join("agy-perm");
        let conv_dir = agy_perm_root.join("brain").join(agy_id);
        let locked = conv_dir.join(".system_generated");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let ctx = AdapterSyncContext::from_store_for_test(&store, "antigravity-cli").unwrap();
        let perm_out = antigravity::scan_roots_for_sync_output(
            &[agy_perm_root],
            &[],
            AntigravityAdapter::Cli,
            &ctx,
            None,
            true,
            false,
        )
        .unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(perm_out.reconcile, Some(ReconcilePlan::PartialInventory(_))));

        let omp_home = dir.path().join("omp-home");
        let omp_primary = omp_home.join(".omp/agent/sessions");
        let omp_profiles = omp_home.join(".omp/profiles");
        fs::create_dir_all(&omp_primary).unwrap();
        fs::create_dir_all(&omp_profiles).unwrap();
        fs::set_permissions(&omp_profiles, fs::Permissions::from_mode(0o000)).unwrap();
        let (dirs, missing, issues) =
            crate::adapters::omp::resolve_omp_session_dirs_for_sync_from(&omp_home, None, None);
        fs::set_permissions(&omp_profiles, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!dirs.is_empty());
        assert!(!issues.is_empty());
        let ctx = AdapterSyncContext::from_store_for_test(&store, "omp").unwrap();
        let omp_out = pi_session::scan_for_sync_output(
            &dirs,
            &missing,
            issues,
            &ctx,
            ScanSettings { since_ts: None, include_events: true, force: false },
            Format::Omp,
        )
        .unwrap();
        assert!(matches!(omp_out.reconcile, Some(ReconcilePlan::PartialInventory(_))));
    }

    let gem_root = dir.path().join("gemini-shadow");
    let gem_chats = gem_root.join("hash/chats");
    fs::create_dir_all(&gem_chats).unwrap();
    let gem_json = gem_chats.join("session-shadow.json");
    let gem_jsonl = gem_chats.join("session-shadow.jsonl");
    fs::write(
        &gem_json,
        r#"{"sessionId":"gem-real-id","messages":[{"type":"user","content":"hi","timestamp":"2026-10-01T00:00:00Z"}]}"#,
    )
    .unwrap();
    fs::write(&gem_jsonl, "{mid-write").unwrap();
    seed_session(&store, "gemini-cli", "gem-real-id", Some(&gem_json));
    let ctx = AdapterSyncContext::from_store_for_test(&store, "gemini-cli").unwrap();
    let gem_live = live_set(
        gemini::scan_gemini_for_sync_output(&gem_root, &ctx, Some(i64::MAX), true, false)
            .unwrap()
            .reconcile,
    );
    assert!(gem_live.contains("gem-real-id"));
}
