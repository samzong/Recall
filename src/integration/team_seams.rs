use crate::db::search::TimeRange;
use crate::db::store::Store;
use crate::export::{ExportIncludes, ExportOptions, ExportTransform, write_jsonl_with_transform};
use crate::project_scope::ProjectScope;
use crate::types::{Message, RawSessionEvent, Role, Session};

fn session(id: &str, remote: &str) -> Session {
    Session {
        source: "codex".to_string(),
        source_id: format!("raw-{id}"),
        title: format!("Session {id}"),
        directory: Some("/work/acme/api".to_string()),
        repo_remote: Some(remote.to_string()),
        started_at: 1_800_000_000_000,
        message_count: 1,
        ..crate::types::test_support::session(id)
    }
}

fn message(id: &str, content: &str) -> Message {
    Message {
        session_id: id.to_string(),
        role: Role::User,
        content: content.to_string(),
        timestamp: Some(1_800_000_000_000),
        seq: 0,
        ..Default::default()
    }
}

fn event(kind: &str, target: &str, summary: &str) -> RawSessionEvent {
    RawSessionEvent {
        kind: kind.to_string(),
        actor: "assistant".to_string(),
        target: Some(target.to_string()),
        summary: Some(summary.to_string()),
        source_path: Some("/Users/dev/.codex/sessions/a.jsonl".to_string()),
        ..Default::default()
    }
}

fn persist(store: &Store, id: &str, content: &str, events: &[RawSessionEvent]) {
    let events: Vec<RawSessionEvent> = events
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, mut event)| {
            event.event_seq = u32::try_from(index).unwrap();
            event
        })
        .collect();
    let events = events.as_slice();
    store
        .persist_session_with_usage_and_events(
            &session(id, "github.com/acme/api"),
            &[message(id, content)],
            &[],
            Some(1),
            events,
            Some(1),
        )
        .unwrap();
}

fn options() -> ExportOptions {
    ExportOptions {
        session_ids: Vec::new(),
        sources: None,
        time_range: TimeRange::All,
        scope: ProjectScope::Global,
        thread_role: None,
        limit: None,
        includes: ExportIncludes::full(),
    }
}

fn export(store: &Store, transform: ExportTransform) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    write_jsonl_with_transform(store, &options(), &mut out, false, false, transform).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn cursor_of(records: &[serde_json::Value]) -> i64 {
    let last = records.last().unwrap();
    assert_eq!(last["record_type"], "cursor");
    assert_eq!(last["protocol_version"], 2);
    last["cursor"].as_str().unwrap().parse().unwrap()
}

#[test]
fn cursor_export_is_incremental_and_skips_retracted_sessions() {
    let store = Store::open_in_memory().unwrap();
    persist(&store, "a", "first", &[]);
    persist(&store, "b", "second", &[]);

    let first = export(&store, ExportTransform { since_cursor: Some(0), ..Default::default() });
    assert_eq!(first.len(), 3);
    let cursor = cursor_of(&first);
    assert!(cursor >= 2);

    let idle = export(&store, ExportTransform { since_cursor: Some(cursor), ..Default::default() });
    assert_eq!(idle.len(), 1);
    assert_eq!(cursor_of(&idle), cursor);

    persist(&store, "a", "first, edited", &[]);
    let changed =
        export(&store, ExportTransform { since_cursor: Some(cursor), ..Default::default() });
    assert_eq!(changed.len(), 2);
    assert_eq!(changed[0]["session"]["source_id"], "raw-a");
    let next = cursor_of(&changed);
    assert!(next > cursor);

    assert!(store.mark_session_retracted("b").unwrap().is_some());
    persist(&store, "b", "second, edited", &[]);
    let after = export(&store, ExportTransform { since_cursor: Some(next), ..Default::default() });
    assert_eq!(after.len(), 1);

    let plain = export(&store, ExportTransform::default());
    assert_eq!(plain.len(), 2);
    let retracted = plain.iter().find(|record| record["session"]["source_id"] == "raw-b").unwrap();
    assert_eq!(retracted["session"]["local_only"], true);
    let kept = plain.iter().find(|record| record["session"]["source_id"] == "raw-a").unwrap();
    assert!(kept["session"].get("local_only").is_none());
}

mod changes;

#[test]
fn export_exposes_git_lineage_and_observations() {
    let store = Store::open_in_memory().unwrap();
    persist(
        &store,
        "a",
        "work",
        &[
            event("command", "git checkout -b feat/idempotency", "switched"),
            event("command", "git commit -m 'add table'", "[feat/idempotency 1a2b3c4] add table"),
            event("command", "gh pr create --fill", "https://github.com/acme/api/pull/418"),
        ],
    );
    store.set_git_head("a", Some("feat/idempotency"), Some("1a2b3c4d5e6f")).unwrap();

    let records = export(&store, ExportTransform::default());
    let session = &records[0]["session"];
    assert_eq!(session["git_branch"], "feat/idempotency");
    assert_eq!(session["head_commit"], "1a2b3c4d5e6f");
    let actions: Vec<&str> = session["git_observations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["branch_create", "commit", "pr_create"]);
}

#[test]
fn transform_redacts_strips_paths_and_keeps_project_files_only() {
    let store = Store::open_in_memory().unwrap();
    let secret = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    let mut command = event("command", "restore", "restored");
    command.files = crate::adapters::events::shell_file_evidence(
        &format!(
            "git -C /outside restore -- private.rs && git -C /work/acme/api restore -- {secret}"
        ),
        None,
    )
    .0;
    assert_eq!(command.files.len(), 2);
    persist(
        &store,
        "a",
        &format!("key {secret} in /work/acme/api/src/lib.rs"),
        &[
            command,
            event("file_read", "/etc/passwd", "read /etc/passwd"),
            event("file_write", "/work/acme/api/src/lib.rs", "wrote /work/acme/api/src/lib.rs"),
        ],
    );
    let transform = ExportTransform {
        events_hot: true,
        event_files: true,
        filter_event_files_to_project: true,
        redact_secrets: true,
        strip_host_paths: true,
        ..Default::default()
    };
    let records = export(&store, transform);
    let text = serde_json::to_string(&records).unwrap();
    assert!(!text.contains("private.rs"));
    assert_eq!(records[0]["event_files"].as_array().unwrap().len(), 1);
    assert_eq!(records[0]["events"][0]["files"][0]["path"], records[0]["event_files"][0]["path"]);
    assert!(!text.contains(secret), "{text}");
    assert!(!text.contains("/work/acme/api"), "{text}");
    assert!(!text.contains("/Users/dev"), "{text}");
    assert!(!text.contains("/etc/passwd"), "{text}");
    assert_eq!(records[0]["session"]["directory"], "api");
    let events = records[0]["events"].as_array().unwrap();
    assert!(events.iter().any(|item| item["target"] == "src/lib.rs"));
    assert!(events.iter().all(|item| item["attrs_json"].is_null()));
}

#[cfg(unix)]
fn tar_gz(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut archive = tar::Builder::new(encoder);
    for (name, body, mode) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(*mode);
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        archive.append(&header, *body).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}

#[cfg(unix)]
fn team_script(version: &str) -> String {
    let manifest = serde_json::json!({
        "name": "team", "version": version, "protocol": 2, "min_recall": "1.0.0"
    });
    format!(
        "#!/bin/sh\nif [ \"$1\" = --recall-extension-manifest ]; then\nprintf '%s' '{manifest}'\nfi\n"
    )
}

#[test]
#[cfg(unix)]
fn offline_archive_install_verifies_digest_and_registers_the_binary() {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let bytes = tar_gz(&[("recall-team", team_script("0.1.0").as_bytes(), 0o755)]);
    let archive = work.path().join("recall-team.tar.gz");
    std::fs::write(&archive, &bytes).unwrap();
    let digest = format!("{:x}", Sha256::digest(&bytes));

    assert!(crate::extension::installed_extension_binary_with_root("team", root.path()).is_none());
    let wrong = "0".repeat(64);
    assert!(
        crate::extension::install_from_archive_with_root(
            root.path(),
            "team",
            &archive,
            Some(&wrong)
        )
        .is_err()
    );
    assert!(crate::extension::installed_extension_binary_with_root("team", root.path()).is_none());
    assert!(
        crate::extension::install_from_archive_with_root(
            root.path(),
            "team",
            &archive,
            Some("not-hex")
        )
        .is_err()
    );

    crate::extension::install_from_archive_with_root(
        root.path(),
        "team",
        &archive,
        Some(&digest.to_uppercase()),
    )
    .unwrap();
    let binary =
        crate::extension::installed_extension_binary_with_root("team", root.path()).unwrap();
    assert!(binary.starts_with(root.path().join("packages")));
    assert!(root.path().join("bin").join("recall-team").exists());
}

#[test]
#[cfg(unix)]
fn offline_archive_install_rejects_wrong_manifest_name() {
    let root = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let script = team_script("0.1.0").replace("\"name\":\"team\"", "\"name\":\"other\"");
    let archive = work.path().join("recall-team.tar.gz");
    std::fs::write(&archive, tar_gz(&[("recall-team", script.as_bytes(), 0o755)])).unwrap();
    assert!(
        crate::extension::install_from_archive_with_root(root.path(), "team", &archive, None)
            .is_err()
    );
    assert!(crate::extension::installed_extension_binary_with_root("team", root.path()).is_none());
}

#[test]
#[cfg(unix)]
fn archive_install_rejects_path_traversal_and_links() {
    let root = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("evil.tar.gz");
    std::fs::write(
        &archive,
        tar_gz(&[
            ("../escaped", b"owned", 0o644),
            ("recall-team", team_script("0.1.0").as_bytes(), 0o755),
        ]),
    )
    .unwrap();
    assert!(
        crate::extension::install_from_archive_with_root(root.path(), "team", &archive, None)
            .is_err()
    );
    assert!(!root.path().parent().unwrap().join("escaped").exists());

    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    header.set_link_name("/etc/passwd").unwrap();
    header.as_old_mut().name[..11].copy_from_slice(b"recall-team");
    header.set_cksum();
    builder.append(&header, std::io::empty()).unwrap();
    let link = work.path().join("link.tar.gz");
    std::fs::write(&link, builder.into_inner().unwrap().finish().unwrap()).unwrap();
    assert!(
        crate::extension::install_from_archive_with_root(root.path(), "team", &link, None).is_err()
    );

    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("../escaped-zip", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut zip, b"owned").unwrap();
    let zip_path = work.path().join("evil.zip");
    std::fs::write(&zip_path, zip.finish().unwrap().into_inner()).unwrap();
    assert!(
        crate::extension::install_from_archive_with_root(root.path(), "team", &zip_path, None)
            .is_err()
    );
    assert!(!root.path().parent().unwrap().join("escaped-zip").exists());
}

#[test]
fn ephemeral_blocks_never_reach_the_index() {
    let wrapped = crate::ephemeral::wrap_ephemeral("t1", "teammate decision: use unique index");
    let input = format!("agent said {wrapped} ok");
    let stored = crate::ephemeral::strip_ephemeral_no_ingest(&input);
    assert_eq!(stored, "agent said  ok");
}

#[test]
fn truncated_pem_private_key_body_is_redacted() {
    let text = "key:\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ\nMIIEpAIBAAKCAQEA1234567890+/==\nnormal trailing line";
    let redacted = crate::share::secrets::redact_text(text);
    assert!(redacted.contains("[REDACTED:private_key]"), "{redacted}");
    assert!(!redacted.contains("b3BlbnNzaC1rZXktdjE"), "{redacted}");
    assert!(!redacted.contains("MIIEpAIBAAKCAQEA"), "{redacted}");
    assert!(redacted.contains("normal trailing line"), "{redacted}");
}

#[test]
fn sync_guards_git_head_for_stale_main_and_live_feature_sessions() {
    use std::process::{Command, Stdio};
    use std::time::{SystemTime, UNIX_EPOCH};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_str().unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-C",
                root,
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "main commit"]);

    let now_ms =
        i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap();
    let old_ms = now_ms - 47 * 24 * 60 * 60 * 1_000;

    let store = Store::open_in_memory().unwrap();
    let raw_old = crate::adapters::RawSession::search_only(
        "old-1",
        Some(root.to_string()),
        old_ms,
        Some(old_ms),
        None,
        vec![crate::adapters::RawMessage {
            role: Role::User,
            content: "old session".into(),
            timestamp: Some(old_ms),
            ..Default::default()
        }],
    );
    let store = crate::sync::persist_raw_session_for_conformance(store, "codex", raw_old).unwrap();
    let old_sess = store.get_native_session("codex", "old-1").unwrap().unwrap();
    let old_meta = store.team_meta(&old_sess.id).unwrap();
    assert_eq!(old_meta.git_branch, None);
    assert_eq!(old_meta.head_commit, None);

    let raw_main = crate::adapters::RawSession::search_only(
        "main-1",
        Some(root.to_string()),
        now_ms - 60_000,
        Some(now_ms),
        None,
        vec![crate::adapters::RawMessage {
            role: Role::User,
            content: "main branch session".into(),
            timestamp: Some(now_ms),
            ..Default::default()
        }],
    );
    let store = crate::sync::persist_raw_session_for_conformance(store, "codex", raw_main).unwrap();
    let main_sess = store.get_native_session("codex", "main-1").unwrap().unwrap();
    let main_meta = store.team_meta(&main_sess.id).unwrap();
    assert_eq!(main_meta.git_branch.as_deref(), Some("main"));
    assert_eq!(main_meta.head_commit, None);

    git(&["checkout", "-q", "-b", "feat/live"]);
    git(&["commit", "-q", "--allow-empty", "-m", "feature commit"]);
    let raw_feat = crate::adapters::RawSession::search_only(
        "feat-1",
        Some(root.to_string()),
        now_ms - 60_000,
        Some(now_ms + 5_000),
        None,
        vec![crate::adapters::RawMessage {
            role: Role::User,
            content: "feature session".into(),
            timestamp: Some(now_ms),
            ..Default::default()
        }],
    );
    let store = crate::sync::persist_raw_session_for_conformance(store, "codex", raw_feat).unwrap();
    let feat_sess = store.get_native_session("codex", "feat-1").unwrap().unwrap();
    let feat_meta = store.team_meta(&feat_sess.id).unwrap();
    assert_eq!(feat_meta.git_branch.as_deref(), Some("feat/live"));
    assert!(feat_meta.head_commit.is_some());

    git(&["checkout", "-q", "-b", "feat/other"]);
    git(&["commit", "-q", "--allow-empty", "-m", "other commit"]);
    let mut raw_feat_old = crate::adapters::RawSession::search_only(
        "feat-1",
        Some(root.to_string()),
        old_ms,
        Some(old_ms + 1_000),
        None,
        vec![crate::adapters::RawMessage {
            role: Role::User,
            content: "feature session refreshed later".into(),
            timestamp: Some(old_ms + 1_000),
            ..Default::default()
        }],
    );
    raw_feat_old.refresh_session_metadata = true;
    let store =
        crate::sync::persist_raw_session_for_conformance(store, "codex", raw_feat_old).unwrap();
    let after_reprocess = store.team_meta(&feat_sess.id).unwrap();
    assert_eq!(after_reprocess.git_branch.as_deref(), Some("feat/live"));
    assert_eq!(after_reprocess.head_commit, feat_meta.head_commit);
}

#[test]
fn sync_strips_ephemeral_no_ingest_from_custom_title_and_event_target() {
    let store = Store::open_in_memory().unwrap();
    let wrapped = crate::ephemeral::wrap_ephemeral("team:ana-418", "secret teammate note");
    let mut raw = crate::adapters::RawSession::search_only(
        "ephem-1",
        None,
        1_800_000_000_000,
        Some(1_800_000_001_000),
        None,
        vec![crate::adapters::RawMessage {
            role: Role::User,
            content: "local user question".into(),
            timestamp: Some(1_800_000_000_000),
            ..Default::default()
        }],
    );
    raw.custom_title = Some(wrapped.clone());
    raw.events = vec![event("command", &format!("echo {wrapped}"), &format!("ran {wrapped}"))];
    raw.event_parser_version = Some(1);

    let store = crate::sync::persist_raw_session_for_conformance(store, "codex", raw).unwrap();
    let sess = store.get_native_session("codex", "ephem-1").unwrap().unwrap();
    assert!(!sess.title.contains("secret teammate note"));
    assert_eq!(sess.title, "local user question");
    assert!(!sess.custom_title.as_deref().unwrap_or_default().contains("secret teammate note"));

    let exported = export(&store, ExportTransform::default());
    let serialized = serde_json::to_string(&exported).unwrap();
    assert!(!serialized.contains("secret teammate note"));
    assert!(!serialized.contains("recall-team-ephemeral"));
}
