use super::*;
use crate::adapters::invocation_probe::{InvocationProbeCandidate, InvocationProbeResult};

fn probe_result(candidates: &[(&str, &str)], complete: bool) -> InvocationProbeResult {
    InvocationProbeResult {
        candidates: candidates
            .iter()
            .map(|(source, source_id)| InvocationProbeCandidate {
                source: (*source).into(),
                source_id: (*source_id).into(),
            })
            .collect(),
        complete,
    }
}

#[test]
fn w3d_fresh_nonce_overrides_stale_host_and_unresolved_nonce_falls_back() {
    crate::db::schema::register_sqlite_vec();
    let store = Store::open_in_memory().unwrap();
    let old = Session {
        source: "codex".into(),
        source_id: "old-source".into(),
        ..crate::types::test_support::session("old")
    };
    let fresh = Session {
        source: "codex".into(),
        source_id: "fresh-source".into(),
        ..crate::types::test_support::session("fresh")
    };
    store.insert_session(&old).unwrap();
    store.insert_session(&fresh).unwrap();
    let context = CurrentSessionContext {
        host_identity: Some(SourceSessionIdentity {
            source: "codex".into(),
            source_session_id: old.source_id.clone(),
        }),
    };
    assert_eq!(
        context
            .resolve_with_probe(&store, Some("nonce"), |_| probe_result(
                &[("codex", &fresh.source_id)],
                true
            ))
            .session_id
            .as_deref(),
        Some("fresh")
    );
    for result in [
        probe_result(&[], true),
        probe_result(&[("codex", &fresh.source_id)], false),
        probe_result(&[("codex", "missing")], true),
        probe_result(&[("codex", &old.source_id), ("codex", &fresh.source_id)], true),
    ] {
        assert_eq!(
            context.resolve_with_probe(&store, Some("nonce"), |_| result).session_id.as_deref(),
            Some("old")
        );
    }
    for nonce in [None, Some(" ")] {
        assert_eq!(
            context
                .resolve_with_probe(&store, nonce, |_| panic!("absent nonce must not probe"))
                .session_id
                .as_deref(),
            Some("old")
        );
    }
}
