use serde_json::{Value, json};

use crate::db::store::Store;
use crate::import::{ImportSummary, import_jsonl, reject_archive_path};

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
