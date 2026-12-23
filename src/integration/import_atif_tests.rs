use std::path::PathBuf;

use serde_json::{Value, json};

use crate::atif::{
    DisjointTokens, RecallActionExt, RecallSessionExt, RecallStepExt, RecallTrajectoryExt,
    insert_recall_extension,
};
use crate::db::search::{SearchEngine, SearchFilters, TimeRange};
use crate::db::store::Store;
use crate::import::{ImportSummary, import_jsonl};
use crate::project_scope::ProjectScope;
use crate::types::{
    CommandEvidenceStatus, EvidenceVisibility, FileEvidence, FileOperation, ParentLink,
    ParentRelation, Role, ThreadRole, TokenSource,
};
use crate::usage::{UsageFilters, build_usage_report};

fn sample_atif_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/atif_v2/examples/session.atif.jsonl")
}

fn usage_totals(store: &Store) -> crate::usage::TokenTotals {
    build_usage_report(store, &UsageFilters { sources: None, time_range: TimeRange::All })
        .unwrap()
        .summary
        .tokens
}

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
fn imports_upstream_sample_searchable_viewable_and_disjoint_usage() {
    let raw = std::fs::read_to_string(sample_atif_path()).unwrap();
    let store = Store::open_in_memory().unwrap();

    let summary = import_jsonl(&store, false, raw.as_bytes()).unwrap();
    assert_eq!(summary, ImportSummary { total: 2, imported: 2, skipped: 0 });

    let search = SearchEngine::new(&store.conn)
        .search("pytest", &SearchFilters::new(ProjectScope::Global), 10)
        .unwrap();
    assert_eq!(search.len(), 1);
    assert_eq!(search[0].session.source, "claude-code");
    assert_eq!(search[0].session.source_id, "traj-1");
    assert_eq!(search[0].session.title, "Run pytest on auth.");
    assert_eq!(search[0].session.directory.as_deref(), Some("/workspace"));

    let primary = store.get_session_by_source_id("claude-code", "traj-1").unwrap().unwrap();
    let messages = store.get_messages(&primary.id).unwrap();
    assert_eq!(
        messages.iter().map(|m| (m.seq, m.role.as_str(), m.content.as_str())).collect::<Vec<_>>(),
        vec![
            (0, "user", "Run pytest on auth."),
            (1, "assistant", "Running pytest now."),
            (2, "assistant", "All auth tests pass."),
        ]
    );

    let events = store.list_session_events_for_session(&primary.id).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "command");
    assert_eq!(events[0].name.as_deref(), Some("Bash"));
    assert_eq!(events[0].target.as_deref(), Some("pytest test_auth.py"));
    assert_eq!(events[0].status.as_deref(), Some("ok"));
    assert_eq!(events[0].summary.as_deref(), Some("1 passed in 0.12s"));
    assert_eq!(events[0].tool_call_id.as_deref(), Some("toolu_01"));
    assert_eq!(events[0].message_seq, Some(1));

    let retry = store.get_session_by_source_id("claude-code", "traj-1#retry-1").unwrap().unwrap();
    assert_eq!(retry.title, "traj-1#retry-1");
    let retry_msgs = store.get_messages(&retry.id).unwrap();
    assert_eq!(retry_msgs.len(), 1);
    assert_eq!(retry_msgs[0].role, Role::Assistant);
    assert_eq!(retry_msgs[0].content, " accidental extra edit...");

    let tokens = usage_totals(&store);
    assert_eq!(tokens.input_tokens, 400);
    assert_eq!(tokens.output_tokens, 75);
    assert_eq!(tokens.cache_read_tokens, 3400);
    assert_eq!(tokens.cache_write_tokens, 0);
    assert_eq!(tokens.reasoning_tokens, 0);
    assert_eq!(
        tokens.input_tokens
            + tokens.output_tokens
            + tokens.cache_read_tokens
            + tokens.cache_write_tokens
            + tokens.reasoning_tokens,
        tokens.total_tokens
    );
    assert_eq!(tokens.total_tokens, 3875);

    let second = import_jsonl(&store, false, raw.as_bytes()).unwrap();
    assert_eq!(second, ImportSummary { total: 2, imported: 0, skipped: 2 });
}

#[test]
fn dry_run_atif_reports_counts_without_mutating_database() {
    let raw = std::fs::read_to_string(sample_atif_path()).unwrap();
    let store = Store::open_in_memory().unwrap();
    let changes_before = store.conn.total_changes();

    let summary = import_jsonl(&store, true, raw.as_bytes()).unwrap();
    assert_eq!(summary, ImportSummary { total: 2, imported: 2, skipped: 0 });
    assert_eq!(store.conn.total_changes(), changes_before);
    assert_eq!(store.stats().unwrap(), (0, 0));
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

    let tokens = usage_totals(&store);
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

#[test]
fn roundtrip_preserves_recall_extensions_message_order_and_tokens() {
    let disjoint = DisjointTokens {
        input_tokens: 150,
        output_tokens: 40,
        cache_read_tokens: 300,
        cache_write_tokens: 50,
        reasoning_tokens: 20,
    };
    let step_metrics = disjoint.to_step_metrics().unwrap();
    let final_metrics = disjoint.to_final_metrics(Some(4), Some(1), Some(2000.0)).unwrap();

    let mut session_ext = None;
    insert_recall_extension(
        &mut session_ext,
        &RecallSessionExt {
            session_id: Some("orig-uuid-1".to_owned()),
            source: Some("gemini-cli".to_owned()),
            source_id: Some("gem-session-9".to_owned()),
            directory: Some("/work/recall".to_owned()),
            repo_remote: Some("github.com/recall-org/Recall".to_owned()),
            repo_slug: Some("recall-org/Recall".to_owned()),
            repo_name: Some("Recall".to_owned()),
            entrypoint: Some("cli".to_owned()),
            custom_title: Some("Custom ATIF Title".to_owned()),
            summary: Some("Preserved summary".to_owned()),
            duration_minutes: Some(4),
            source_file_path: Some("/tmp/gem.json".to_owned()),
            local_only: None,
            thread_role: Some(ThreadRole::Subagent),
            parents: vec![ParentLink {
                relation: ParentRelation::Spawn,
                source: "gemini-cli".to_owned(),
                source_id: "gem-parent-1".to_owned(),
            }],
        },
    )
    .unwrap();

    let mut traj_ext = None;
    insert_recall_extension(
        &mut traj_ext,
        &RecallTrajectoryExt {
            source: Some("gemini-cli".to_owned()),
            source_id: Some("gem-session-9".to_owned()),
            thread_role: Some(ThreadRole::Subagent),
            ..Default::default()
        },
    )
    .unwrap();

    let mut step_user_ext = None;
    insert_recall_extension(
        &mut step_user_ext,
        &RecallStepExt { message_seq: Some(0), ..Default::default() },
    )
    .unwrap();

    let mut step_agent_ext = None;
    insert_recall_extension(
        &mut step_agent_ext,
        &RecallStepExt {
            message_seq: Some(1),
            usage_event_keys: vec!["usage-k1".to_owned()],
            token_source: Some(TokenSource::Observed),
            visibility: Some(EvidenceVisibility::Visible),
            is_meta: Some(false),
            ..Default::default()
        },
    )
    .unwrap();

    let mut action_ext = None;
    insert_recall_extension(
        &mut action_ext,
        &RecallActionExt {
            event_seq: Some(0),
            kind: Some("file_write".to_owned()),
            status: Some("ok".to_owned()),
            target: Some("src/lib.rs".to_owned()),
            command_evidence_status: Some(CommandEvidenceStatus::Complete),
            files: vec![FileEvidence::call("src/lib.rs".to_owned(), FileOperation::Write, None)],
            source_event_id: Some("ev-write-1".to_owned()),
            tool_call_id: Some("call-write-1".to_owned()),
        },
    )
    .unwrap();

    let payload = ndjson(&[
        atif_meta(),
        json!({
            "type":"session","session_id":"sess-rt-1",
            "session":{"title":"Roundtrip ATIF Session","start_time":"2026-10-30T18:00:00Z","end_time":"2026-10-30T18:00:04Z","final_metrics":final_metrics,"extensions":session_ext}
        }),
        json!({
            "type":"trajectory","session_id":"sess-rt-1","trajectory_id":"traj-rt-1",
            "trajectory":{
                "title":"Roundtrip ATIF Session","start_time":"2026-10-30T18:00:00Z","end_time":"2026-10-30T18:00:04Z",
                "agent":{"name":"gemini-cli","model":{"name":"gemini-2.5-pro","provider":"google"}},
                "environments":[{"cwd":"/work/recall","vcs":{"repo_uri":"https://github.com/recall-org/Recall.git"}}],
                "step_count":4,"first_step_id":1,"final_metrics":final_metrics,"extensions":traj_ext
            }
        }),
        json!({"type":"step","session_id":"sess-rt-1","trajectory_id":"traj-rt-1","step":{"step_id":1,"source":"system","start_time":"2026-10-30T18:00:00Z","content":[{"type":"text","text":"System prompt must not become a Recall message"}]}}),
        json!({"type":"step","session_id":"sess-rt-1","trajectory_id":"traj-rt-1","step":{"step_id":2,"source":"user","start_time":"2026-10-30T18:00:01Z","content":[{"type":"text","text":"Edit lib.rs"}],"extensions":step_user_ext}}),
        json!({
            "type":"step","session_id":"sess-rt-1","trajectory_id":"traj-rt-1",
            "step":{
                "step_id":3,"source":"agent","start_time":"2026-10-30T18:00:02Z",
                "content":[{"type":"action","action_id":"call-write-1"}],
                "actions":[{"action_id":"call-write-1","event_ids":["ev-write-1"],"type":"tool","name":"edit_file","output":[{"type":"text","text":"ok"}],"canonical":{"type":"file_write","file_write":{"path":"src/lib.rs","operation":"edit"}},"extensions":action_ext}]
            }
        }),
        json!({"type":"step","session_id":"sess-rt-1","trajectory_id":"traj-rt-1","step":{"step_id":4,"source":"agent","start_time":"2026-10-30T18:00:04Z","content":[{"type":"text","text":"Updated src/lib.rs."}],"metrics":step_metrics,"extensions":step_agent_ext}}),
    ]);

    let store = Store::open_in_memory().unwrap();
    assert_eq!(
        import_jsonl(&store, false, payload.as_bytes()).unwrap(),
        ImportSummary { total: 1, imported: 1, skipped: 0 }
    );

    let session = store.get_session_by_source_id("gemini-cli", "gem-session-9").unwrap().unwrap();
    assert_eq!(session.title, "Roundtrip ATIF Session");
    assert_eq!(session.custom_title.as_deref(), Some("Custom ATIF Title"));
    assert_eq!(session.summary.as_deref(), Some("Preserved summary"));
    assert_eq!(session.entrypoint.as_deref(), Some("cli"));
    assert_eq!(session.duration_minutes, Some(4));
    assert_eq!(session.source_file_path.as_deref(), Some("/tmp/gem.json"));
    assert_eq!(session.message_count, 2);

    let messages = store.get_messages(&session.id).unwrap();
    assert_eq!(
        messages.iter().map(|m| (m.seq, m.role.as_str(), m.content.as_str())).collect::<Vec<_>>(),
        vec![(0, "user", "Edit lib.rs"), (1, "assistant", "Updated src/lib.rs.")]
    );

    let events = store.list_session_events_for_session(&session.id).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "file_write");
    assert_eq!(events[0].command_evidence_status, Some(CommandEvidenceStatus::Complete));
    assert_eq!(events[0].files[0].path, "src/lib.rs");

    let tokens = usage_totals(&store);
    assert_eq!(
        (
            tokens.input_tokens,
            tokens.output_tokens,
            tokens.cache_read_tokens,
            tokens.cache_write_tokens,
            tokens.reasoning_tokens,
            tokens.total_tokens
        ),
        (150, 40, 300, 50, 20, 560)
    );

    let topology = store.session_topology(&session.id).unwrap();
    assert_eq!(topology.thread_role, Some(ThreadRole::Subagent));
    assert_eq!(
        topology.parents,
        vec![ParentLink {
            relation: ParentRelation::Spawn,
            source: "gemini-cli".to_owned(),
            source_id: "gem-parent-1".to_owned()
        }]
    );

    let second = Store::open_in_memory().unwrap();
    import_jsonl(&second, false, payload.as_bytes()).unwrap();
    let second_tokens = usage_totals(&second);
    assert_eq!(second_tokens.total_tokens, tokens.total_tokens);
    assert_eq!(second_tokens.input_tokens, tokens.input_tokens);
    assert_eq!(second_tokens.cache_read_tokens, tokens.cache_read_tokens);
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
    assert_eq!(usage_totals(&store).total_tokens, 0);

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
                source_id: "t-root".to_owned()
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
    let single_tokens = usage_totals(&single_store);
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
