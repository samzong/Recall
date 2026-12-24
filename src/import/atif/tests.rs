use serde_json::{Value, json};

use crate::db::search::TimeRange;
use crate::db::store::Store;
use crate::import::{ImportSummary, import_jsonl, reject_archive_path};
use crate::types::{ParentLink, ParentRelation, ThreadRole};
use crate::usage::{UsageFilters, build_usage_report};

fn ndjson(records: &[Value]) -> String {
    let mut out = String::new();
    for record in records {
        out.push_str(&record.to_string());
        out.push('\n');
    }
    out
}

fn atif_meta() -> Value {
    json!({"type": "meta", "meta": {"schema_version": "ATIF-v2.0", "document_type": "trajectories"}})
}

#[test]
fn rejects_atif_events_and_unsupported_versions() {
    let store = Store::open_in_memory().unwrap();

    let events_doc =
        json!({"type":"meta","meta":{"schema_version":"ATIF-v2.0","document_type":"events"}})
            .to_string();
    let err = import_jsonl(&store, false, events_doc.as_bytes()).unwrap_err();
    assert!(
        err.to_string().contains("events") && err.to_string().contains("trajectories"),
        "{err}"
    );

    let v1_doc =
        json!({"type":"meta","meta":{"schema_version":"ATIF-v1.0","document_type":"trajectories"}})
            .to_string();
    let err = import_jsonl(&store, false, v1_doc.as_bytes()).unwrap_err();
    assert!(err.to_string().contains("ATIF-v1.0"), "{err}");

    let top_level_v1 =
        json!({"schema_version":"ATIF-v1.6","session_id":"s1","steps":[]}).to_string();
    let err = import_jsonl(&store, false, top_level_v1.as_bytes()).unwrap_err();
    assert!(
        err.to_string().contains("ATIF-v1.6") && err.to_string().contains("ATIF-v2.0"),
        "{err}"
    );
    assert_eq!(store.stats().unwrap(), (0, 0));
}

#[test]
fn rejects_archive_extensions_and_binary_magic_bytes() {
    for path in [
        "bundle.atif.tar.zst",
        "archive.tar.zst",
        "raw.zst",
        "bundle.tar.gz",
        "bundle.tgz",
        "bundle.tar",
        "UPPER.ATIF.TAR.ZST",
    ] {
        let err = reject_archive_path(path).unwrap_err();
        assert!(err.to_string().contains(".atif.jsonl"), "path={path}, err={err}");
    }
    assert!(reject_archive_path("session.atif.jsonl").is_ok());

    let store = Store::open_in_memory().unwrap();
    let zstd = [0x28_u8, 0xB5, 0x2F, 0xFD, 0x00, 0x01];
    assert!(
        import_jsonl(&store, false, zstd.as_slice()).unwrap_err().to_string().contains("Zstandard")
    );

    let gzip = [0x1F_u8, 0x8B, 0x08, 0x00];
    assert!(import_jsonl(&store, false, gzip.as_slice()).unwrap_err().to_string().contains("Gzip"));

    let mut tar = vec![0_u8; 512];
    tar[0..10].copy_from_slice(b"meta.jsonl");
    tar[257..263].copy_from_slice(b"ustar\0");
    assert!(import_jsonl(&store, false, tar.as_slice()).unwrap_err().to_string().contains("Tar"));

    let padding = "x".repeat(120);
    let jsonl_with_ustar = format!(
        "{{\"schema_version\":7,\"record_type\":\"session\",\"session\":{{\"source\":\"codex\",\"source_id\":\"ustar-1\",\"title\":\"{padding}\",\"started_at\":100,\"message_count\":1}},\"messages\":[{{\"seq\":0,\"role\":\"user\",\"content\":\"padding ustar text across byte 257 without nul bytes\"}}]}}\n"
    );
    assert!(jsonl_with_ustar.len() > 265);
    assert_eq!(
        import_jsonl(&store, false, jsonl_with_ustar.as_bytes()).unwrap(),
        ImportSummary { total: 1, imported: 1, skipped: 0 }
    );
}

#[test]
fn rejects_invalid_inclusive_tokens_and_structural_violations_atomically() {
    let store = Store::open_in_memory().unwrap();
    let cases = [
        (
            ndjson(&[
                atif_meta(),
                json!({"type":"trajectory","trajectory_id":"t-bad","trajectory":{"agent":{"name":"codex"}}}),
                json!({"type":"step","trajectory_id":"t-bad","step":{"step_id":1,"source":"agent","content":[{"type":"text","text":"hi"}],"metrics":{"input_tokens":100,"cache_read_tokens":200}}}),
            ]),
            "input_tokens",
        ),
        (
            ndjson(&[
                atif_meta(),
                json!({"type":"trajectory","trajectory_id":"t-bad-r","trajectory":{"agent":{"name":"codex"}}}),
                json!({"type":"step","trajectory_id":"t-bad-r","step":{"step_id":1,"source":"agent","content":[{"type":"text","text":"hi"}],"metrics":{"output_tokens":10,"reasoning_tokens":25}}}),
            ]),
            "output_tokens",
        ),
        (
            ndjson(&[
                atif_meta(),
                json!({"type":"trajectory","trajectory_id":"t-gap","trajectory":{"agent":{"name":"codex"}}}),
                json!({"type":"step","trajectory_id":"t-gap","step":{"step_id":1,"source":"user","content":[{"type":"text","text":"a"}]}}),
                json!({"type":"step","trajectory_id":"t-gap","step":{"step_id":3,"source":"agent","content":[{"type":"text","text":"b"}]}}),
            ]),
            "non-contiguous",
        ),
        (
            ndjson(&[
                atif_meta(),
                json!({"type":"step","trajectory_id":"ghost","step":{"step_id":1,"source":"user","content":[{"type":"text","text":"a"}]}}),
            ]),
            "undeclared trajectory_id",
        ),
        (ndjson(&[atif_meta(), atif_meta()]), "duplicate ATIF meta"),
        (
            ndjson(&[atif_meta(), json!({"type":"event","event":{"kind":"step_started"}})]),
            "event records are not allowed",
        ),
    ];

    for (payload, expected) in cases {
        let err = import_jsonl(&store, false, payload.as_bytes()).unwrap_err();
        assert!(err.to_string().contains(expected), "expected '{expected}', got: {err}");
        assert_eq!(store.stats().unwrap(), (0, 0));
    }
}

#[test]
fn external_lineage_derives_topology_and_single_trajectory_session_fallback() {
    let lineage_payload = ndjson(&[
        atif_meta(),
        json!({"type":"session","session_id":"s-lin","session":{"final_metrics":{"total_input_tokens":900,"total_output_tokens":90}}}),
        json!({"type":"trajectory","session_id":"s-lin","trajectory_id":"t-root","trajectory":{"agent":{"name":"Cursor"},"step_count":1}}),
        json!({"type":"step","session_id":"s-lin","trajectory_id":"t-root","step":{"step_id":1,"source":"user","content":[{"type":"text","text":"root"}]}}),
        json!({"type":"trajectory","session_id":"s-lin","trajectory_id":"t-sub","trajectory":{"parent_trajectory_id":"t-root","parent_reason":"subagent","agent":{"name":"Cursor"},"step_count":1}}),
        json!({"type":"step","session_id":"s-lin","trajectory_id":"t-sub","step":{"step_id":1,"source":"agent","content":[{"type":"text","text":"sub"}]}}),
        json!({"type":"trajectory","session_id":"s-lin","trajectory_id":"t-fork","trajectory":{"parent_trajectory_id":"t-root","parent_reason":"fork","agent":{"name":"Cursor"},"step_count":1}}),
        json!({"type":"step","session_id":"s-lin","trajectory_id":"t-fork","step":{"step_id":1,"source":"agent","content":[{"type":"text","text":"fork"}]}}),
        json!({"type":"trajectory","session_id":"s-lin","trajectory_id":"t-cont","trajectory":{"parent_trajectory_id":"t-root","parent_reason":"continuation","agent":{"name":"Cursor"},"step_count":1}}),
        json!({"type":"step","session_id":"s-lin","trajectory_id":"t-cont","step":{"step_id":1,"source":"agent","content":[{"type":"text","text":"cont"}]}}),
    ]);

    let store = Store::open_in_memory().unwrap();
    assert_eq!(
        import_jsonl(&store, false, lineage_payload.as_bytes()).unwrap(),
        ImportSummary { total: 4, imported: 4, skipped: 0 }
    );
    let report =
        build_usage_report(&store, &UsageFilters { sources: None, time_range: TimeRange::All })
            .unwrap();
    assert_eq!(report.summary.tokens.total_tokens, 0);

    for (tid, role, relation) in [
        ("t-sub", Some(ThreadRole::Subagent), ParentRelation::Spawn),
        ("t-fork", None, ParentRelation::Fork),
        ("t-cont", None, ParentRelation::Resume),
    ] {
        let s = store.get_session_by_source_id("cursor", tid).unwrap().unwrap();
        let top = store.session_topology(&s.id).unwrap();
        assert_eq!(top.thread_role, role);
        assert_eq!(
            top.parents,
            vec![ParentLink {
                relation,
                source: "cursor".to_owned(),
                source_id: "t-root".to_owned(),
                parent_action_id: None
            }]
        );
    }

    let single_fallback = ndjson(&[
        atif_meta(),
        json!({"type":"session","session_id":"s-single","session":{"final_metrics":{"total_input_tokens":500,"total_output_tokens":80,"total_cache_read_tokens":200}}}),
        json!({"type":"trajectory","session_id":"s-single","trajectory_id":"t-only","trajectory":{"agent":{"name":"goose"},"step_count":1}}),
        json!({"type":"step","session_id":"s-single","trajectory_id":"t-only","step":{"step_id":1,"source":"user","content":[{"type":"text","text":"single"}]}}),
    ]);

    let single_store = Store::open_in_memory().unwrap();
    import_jsonl(&single_store, false, single_fallback.as_bytes()).unwrap();
    let single_tokens = build_usage_report(
        &single_store,
        &UsageFilters { sources: None, time_range: TimeRange::All },
    )
    .unwrap()
    .summary
    .tokens;
    assert_eq!(
        (
            single_tokens.input_tokens,
            single_tokens.cache_read_tokens,
            single_tokens.output_tokens,
            single_tokens.total_tokens
        ),
        (300, 200, 80, 580)
    );
}

#[test]
fn standalone_trajectory_tolerates_clock_skew_and_uses_final_metrics_fallback() {
    let payload = ndjson(&[
        atif_meta(),
        json!({
            "type":"trajectory",
            "trajectory_id":"standalone-codex-1",
            "trajectory":{
                "agent":{"name":"Codex","model":{"name":"gpt-5","provider":"openai","reasoning_effort":"high"}},
                "environments":[{"cwd":"/repo/app","vcs":{"repo_uri":"https://github.com/recall-org/Recall.git"}}],
                "final_metrics":{"total_input_tokens":500,"total_output_tokens":120,"total_cache_read_tokens":300,"total_reasoning_tokens":40}
            }
        }),
        json!({"type":"step","trajectory_id":"standalone-codex-1","step":{"step_id":1,"source":"user","start_time":"2026-10-30T18:00:10Z","content":[{"type":"text","text":"Check clock skew"}]}}),
        json!({"type":"step","trajectory_id":"standalone-codex-1","step":{"step_id":2,"source":"agent","start_time":"2026-10-30T18:00:05Z","content":[{"type":"text","text":"Handled skew"}]}}),
    ]);

    let store = Store::open_in_memory().unwrap();
    let summary = import_jsonl(&store, false, payload.as_bytes()).unwrap();
    assert_eq!(summary, ImportSummary { total: 1, imported: 1, skipped: 0 });

    let session = store.get_session_by_source_id("codex", "standalone-codex-1").unwrap().unwrap();
    assert_eq!(session.title, "Check clock skew");
    assert_eq!(session.directory.as_deref(), Some("/repo/app"));
    assert_eq!(session.repo_remote.as_deref(), Some("github.com/recall-org/Recall"));
    assert_eq!(session.repo_slug.as_deref(), Some("recall-org/Recall"));
    assert_eq!(session.repo_name.as_deref(), Some("Recall"));

    let tokens =
        build_usage_report(&store, &UsageFilters { sources: None, time_range: TimeRange::All })
            .unwrap()
            .summary
            .tokens;
    assert_eq!(
        (
            tokens.input_tokens,
            tokens.cache_read_tokens,
            tokens.output_tokens,
            tokens.reasoning_tokens,
            tokens.total_tokens
        ),
        (200, 300, 80, 40, 620)
    );
}
