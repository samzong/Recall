use std::path::PathBuf;

use serde_json::{Value, json};

use crate::atif::{
    DisjointTokens, RecallActionExt, RecallParentLink, RecallSessionExt, RecallStepExt,
    RecallTrajectoryExt, insert_recall_extension,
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
            parents: vec![RecallParentLink {
                relation: ParentRelation::Spawn,
                source: "gemini-cli".to_owned(),
                source_id: "gem-parent-1".to_owned(),
                parent_action_id: None,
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
            source_id: "gem-parent-1".to_owned(),
            parent_action_id: None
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
fn full_mode_child_trajectories_do_not_double_count_parent_prefix_tokens() {
    let fork_with_step_id = ndjson(&[
        atif_meta(),
        json!({"type":"session","session_id":"s-fm","session":{"final_metrics":{"total_input_tokens":1500,"total_output_tokens":15}}}),
        json!({"type":"trajectory","session_id":"s-fm","trajectory_id":"traj-a","trajectory":{"agent":{"name":"claude-code","model":{"name":"claude-sonnet-4-5","provider":"anthropic"}},"step_count":2,"final_metrics":{"total_input_tokens":1000,"total_output_tokens":10}}}),
        json!({"type":"step","session_id":"s-fm","trajectory_id":"traj-a","step":{"step_id":1,"source":"user","content":[{"type":"text","text":"start"}]}}),
        json!({"type":"step","session_id":"s-fm","trajectory_id":"traj-a","step":{"step_id":2,"source":"agent","content":[{"type":"text","text":"first"}],"metrics":{"input_tokens":1000,"output_tokens":10,"response_id":"r1"}}}),
        json!({"type":"trajectory","session_id":"s-fm","trajectory_id":"traj-b","trajectory":{"parent_trajectory_id":"traj-a","parent_reason":"fork","parent_step_id":2,"agent":{"name":"claude-code","model":{"name":"claude-sonnet-4-5","provider":"anthropic"}},"step_count":4,"final_metrics":{"total_input_tokens":1500,"total_output_tokens":15}}}),
        json!({"type":"step","session_id":"s-fm","trajectory_id":"traj-b","step":{"step_id":1,"source":"user","content":[{"type":"text","text":"start"}]}}),
        json!({"type":"step","session_id":"s-fm","trajectory_id":"traj-b","step":{"step_id":2,"source":"agent","content":[{"type":"text","text":"first"}],"metrics":{"input_tokens":1000,"output_tokens":10,"response_id":"r1"}}}),
        json!({"type":"step","session_id":"s-fm","trajectory_id":"traj-b","step":{"step_id":3,"source":"user","content":[{"type":"text","text":"forked prompt"}]}}),
        json!({"type":"step","session_id":"s-fm","trajectory_id":"traj-b","step":{"step_id":4,"source":"agent","content":[{"type":"text","text":"forked reply"}],"metrics":{"input_tokens":500,"output_tokens":5,"response_id":"r2"}}}),
        json!({"type":"trajectory","session_id":"s-fm","trajectory_id":"traj-c","trajectory":{"parent_trajectory_id":"traj-a","parent_reason":"retry","agent":{"name":"claude-code","model":{"name":"claude-sonnet-4-5","provider":"anthropic"}},"step_count":2,"final_metrics":{"total_input_tokens":1000,"total_output_tokens":10}}}),
        json!({"type":"step","session_id":"s-fm","trajectory_id":"traj-c","step":{"step_id":1,"source":"user","content":[{"type":"text","text":"start"}]}}),
        json!({"type":"step","session_id":"s-fm","trajectory_id":"traj-c","step":{"step_id":2,"source":"agent","content":[{"type":"text","text":"first"}],"metrics":{"input_tokens":1000,"output_tokens":10,"response_id":"r1"}}}),
    ]);

    let store = Store::open_in_memory().unwrap();
    assert_eq!(
        import_jsonl(&store, false, fork_with_step_id.as_bytes()).unwrap(),
        ImportSummary { total: 3, imported: 3, skipped: 0 }
    );

    let child_b = store.get_session_by_source_id("claude-code", "traj-b").unwrap().unwrap();
    assert_eq!(store.get_messages(&child_b.id).unwrap().len(), 4);

    let tokens = usage_totals(&store);
    assert_eq!(tokens.input_tokens, 1500);
    assert_eq!(tokens.output_tokens, 15);
    assert_eq!(tokens.total_tokens, 1515);
}

#[test]
fn subagent_and_compaction_children_preserve_native_and_final_metrics_usage() {
    let subagent_doc = ndjson(&[
        atif_meta(),
        json!({"type":"session","session_id":"sess-sub","session":{"final_metrics":{"total_input_tokens":800,"total_output_tokens":45}}}),
        json!({"type":"trajectory","session_id":"sess-sub","trajectory_id":"traj-root","trajectory":{"agent":{"name":"claude-code","model":{"name":"claude-sonnet-4-5","provider":"anthropic"}},"step_count":2}}),
        json!({"type":"step","session_id":"sess-sub","trajectory_id":"traj-root","step":{"step_id":1,"source":"agent","content":[{"type":"text","text":"spawn"}],"metrics":{"input_tokens":300,"output_tokens":20}}}),
        json!({"type":"step","session_id":"sess-sub","trajectory_id":"traj-root","step":{"step_id":2,"source":"agent","content":[{"type":"text","text":"done"}],"metrics":{"input_tokens":350,"output_tokens":15}}}),
        json!({"type":"trajectory","session_id":"sess-sub","trajectory_id":"traj-sub-1","trajectory":{"parent_trajectory_id":"traj-root","parent_reason":"subagent","parent_step_id":2,"agent":{"name":"claude-code","model":{"name":"claude-sonnet-4-5","provider":"anthropic"}},"step_count":1,"first_step_id":1}}),
        json!({"type":"step","session_id":"sess-sub","trajectory_id":"traj-sub-1","step":{"step_id":1,"source":"agent","content":[{"type":"text","text":"subagent work"}],"metrics":{"input_tokens":150,"output_tokens":10}}}),
    ]);

    let store = Store::open_in_memory().unwrap();
    assert_eq!(
        import_jsonl(&store, false, subagent_doc.as_bytes()).unwrap(),
        ImportSummary { total: 2, imported: 2, skipped: 0 }
    );
    let tokens = usage_totals(&store);
    assert_eq!((tokens.input_tokens, tokens.output_tokens, tokens.total_tokens), (800, 45, 845));

    let subagent_final_only = ndjson(&[
        atif_meta(),
        json!({"type":"session","session_id":"sess-sf","session":{}}),
        json!({"type":"trajectory","session_id":"sess-sf","trajectory_id":"root-sf","trajectory":{"agent":{"name":"codex"},"step_count":2}}),
        json!({"type":"step","session_id":"sess-sf","trajectory_id":"root-sf","step":{"step_id":1,"source":"user","content":[{"type":"text","text":"go"}]}}),
        json!({"type":"step","session_id":"sess-sf","trajectory_id":"root-sf","step":{"step_id":2,"source":"agent","content":[{"type":"text","text":"ok"}],"metrics":{"input_tokens":200,"output_tokens":20}}}),
        json!({"type":"trajectory","session_id":"sess-sf","trajectory_id":"sub-sf","trajectory":{"parent_trajectory_id":"root-sf","parent_reason":"subagent","parent_step_id":2,"agent":{"name":"codex"},"step_count":1,"final_metrics":{"total_input_tokens":120,"total_output_tokens":12}}}),
        json!({"type":"step","session_id":"sess-sf","trajectory_id":"sub-sf","step":{"step_id":1,"source":"agent","content":[{"type":"text","text":"final only"}]}}),
    ]);

    let sf_store = Store::open_in_memory().unwrap();
    import_jsonl(&sf_store, false, subagent_final_only.as_bytes()).unwrap();
    let sf_tokens = usage_totals(&sf_store);
    assert_eq!(
        (sf_tokens.input_tokens, sf_tokens.output_tokens, sf_tokens.total_tokens),
        (320, 32, 352)
    );
}
