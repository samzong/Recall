use std::io::Cursor;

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
            event.event_seq = index as u32;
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

    assert!(store.mark_session_retracted("b").unwrap());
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
    persist(
        &store,
        "a",
        &format!("key {secret} in /work/acme/api/src/lib.rs"),
        &[
            event("file_read", "/etc/passwd", "read /etc/passwd"),
            event("file_write", "/work/acme/api/src/lib.rs", "wrote /work/acme/api/src/lib.rs"),
        ],
    );
    let transform = ExportTransform {
        events_hot: true,
        filter_event_files_to_project: true,
        redact_secrets: true,
        strip_host_paths: true,
        since_cursor: None,
    };
    let records = export(&store, transform);
    let text = serde_json::to_string(&records).unwrap();
    assert!(!text.contains(secret), "{text}");
    assert!(!text.contains("/work/acme/api"), "{text}");
    assert!(!text.contains("/Users/dev"), "{text}");
    assert!(!text.contains("/etc/passwd"), "{text}");
    assert_eq!(records[0]["session"]["directory"], "api");
    let events = records[0]["events"].as_array().unwrap();
    assert!(events.iter().any(|item| item["target"] == "src/lib.rs"));
    assert!(events.iter().all(|item| item["attrs_json"].is_null()));
}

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

    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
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
