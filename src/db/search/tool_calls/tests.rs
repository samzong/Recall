use super::*;
use crate::db::search::{MatchMode, TimeBounds, TimeRange};
use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::types::{Message, RawSessionEvent, Role, Session};

fn sample_session(id: &str, source: &str, directory: &str, started_at: i64) -> Session {
    Session {
        id: id.to_string(),
        source: source.to_string(),
        source_id: format!("native-{id}"),
        title: format!("Title {id}"),
        directory: Some(directory.to_string()),
        started_at,
        updated_at: Some(started_at + 10_000),
        message_count: 3,
        entrypoint: None,
        custom_title: None,
        summary: None,
        duration_minutes: None,
        source_file_path: None,
        is_import: false,
        repo_remote: Some("github.com/samzong/Recall".to_string()),
        repo_slug: Some("samzong/Recall".to_string()),
        repo_name: Some("Recall".to_string()),
        locations: Vec::new(),
        alternative_versions: 0,
    }
}

fn insert_events(
    store: &Store,
    session_id: &str,
    source: &str,
    source_id: &str,
    events: &[RawSessionEvent],
    version: u32,
) {
    let tx = store.conn.unchecked_transaction().unwrap();
    crate::db::event_store::replace_session_events(
        &tx,
        session_id,
        source,
        source_id,
        events,
        Some(version),
        None,
    )
    .unwrap();
    tx.commit().unwrap();
}

#[derive(Clone, Copy)]
struct EventFixture<'a> {
    seq: u32,
    kind: &'a str,
    name: Option<&'a str>,
    target: Option<&'a str>,
    status: Option<&'a str>,
    summary: Option<&'a str>,
    tool_call_id: Option<&'a str>,
    timestamp: i64,
    message_seq: Option<u32>,
}

fn raw_event(spec: EventFixture<'_>) -> RawSessionEvent {
    RawSessionEvent {
        event_seq: spec.seq,
        timestamp: Some(spec.timestamp),
        kind: spec.kind.to_string(),
        actor: if spec.kind == "tool_result" { "tool" } else { "assistant" }.to_string(),
        name: spec.name.map(str::to_string),
        status: spec.status.map(str::to_string),
        target: spec.target.map(str::to_string),
        message_seq: spec.message_seq,
        summary: spec.summary.map(str::to_string),
        source_path: None,
        source_event_id: Some(format!("ev-{}", spec.seq)),
        tool_call_id: spec.tool_call_id.map(str::to_string),
        is_meta: None,
        visibility: None,
        attrs_json: Some("{\"ok\":true}".to_string()),
        parser_version: 1,
        files: Vec::new(),
        command_evidence_status: None,
        ..Default::default()
    }
}

fn base_query() -> ToolCallSearchQuery {
    ToolCallSearchQuery {
        status: ToolCallStatusFilter::Error,
        tools: Vec::new(),
        kind: None,
        query: None,
        match_mode: MatchMode::Literal,
        sources: None,
        scope: ProjectScope::Global,
        time_range: TimeRange::All,
        time_bounds: TimeBounds::default(),
        session_ids: None,
        thread_role: None,
        excluded_session_id: None,
        group_by: ToolCallGroupBy::Events,
        around: 0,
        limit: 10,
    }
}

#[test]
fn search_tool_calls_pairs_names_targets_next_same_tool_and_compressed_payloads() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&sample_session("s1", "codex", "/repo", 1_000)).unwrap();
    store
        .insert_messages(&[
            Message {
                session_id: "s1".into(),
                role: Role::User,
                content: "run cargo test".into(),
                timestamp: Some(1_000),
                seq: 0,
                ..Default::default()
            },
            Message {
                session_id: "s1".into(),
                role: Role::Assistant,
                content: "cargo failed with SIGBUS".into(),
                timestamp: Some(2_000),
                seq: 1,
                ..Default::default()
            },
            Message {
                session_id: "s1".into(),
                role: Role::Assistant,
                content: "fixed by switching binary".into(),
                timestamp: Some(3_000),
                seq: 2,
                ..Default::default()
            },
        ])
        .unwrap();

    let events = vec![
        raw_event(EventFixture {
            seq: 0,
            kind: "command",
            name: Some("exec_command"),
            target: Some("cargo test"),
            status: Some("completed"),
            summary: None,
            tool_call_id: Some("c1"),
            timestamp: 2_000,
            message_seq: Some(1),
        }),
        raw_event(EventFixture {
            seq: 1,
            kind: "tool_result",
            name: None,
            target: None,
            status: Some("error"),
            summary: Some(
                r#"[{"type":"input_text","text":"Script failed\nWall time 0.2 seconds\nOutput:\n"},{"type":"input_text","text":"Script error:\nSIGBUS in worker"}]"#,
            ),
            tool_call_id: Some("c1"),
            timestamp: 2_100,
            message_seq: Some(1),
        }),
        raw_event(EventFixture {
            seq: 2,
            kind: "command",
            name: Some("exec_command"),
            target: Some("cargo test --lib"),
            status: Some("completed"),
            summary: None,
            tool_call_id: Some("c2"),
            timestamp: 2_500,
            message_seq: Some(1),
        }),
        raw_event(EventFixture {
            seq: 3,
            kind: "tool_result",
            name: None,
            target: None,
            status: Some("error"),
            summary: Some("still failing"),
            tool_call_id: Some("c2"),
            timestamp: 2_600,
            message_seq: Some(1),
        }),
        raw_event(EventFixture {
            seq: 4,
            kind: "command",
            name: Some("exec_command"),
            target: Some("cargo test --lib"),
            status: Some("completed"),
            summary: None,
            tool_call_id: Some("c3"),
            timestamp: 3_000,
            message_seq: Some(2),
        }),
        raw_event(EventFixture {
            seq: 5,
            kind: "tool_result",
            name: None,
            target: None,
            status: Some("success"),
            summary: Some("ok"),
            tool_call_id: Some("c3"),
            timestamp: 3_100,
            message_seq: Some(2),
        }),
    ];
    insert_events(&store, "s1", "codex", "native-s1", &events, 7);

    let mut q = base_query();
    q.query = Some("sigbus".to_string());
    q.around = 1;
    let out = SearchEngine::new(&store.conn).search_tool_calls(&q).unwrap();

    assert!(out.scan_complete);
    assert_eq!(out.search_scope, Some("payload"));
    assert_eq!(out.calls.len(), 1);
    let hit = &out.calls[0];
    assert_eq!(hit.tool, "exec_command");
    assert_eq!(hit.kind, "command");
    assert_eq!(hit.target.as_deref(), Some("cargo test"));
    assert_eq!(hit.status.as_deref(), Some("error"));
    assert_eq!(hit.error_excerpt.as_deref(), Some("Script error:\nSIGBUS in worker"));
    assert_eq!(
        hit.next_same_tool,
        Some(NextSameTool { status: Some("error".into()), event_seq: 3 })
    );
    assert_eq!(hit.context_before.len(), 1);
    assert_eq!(hit.context_after.len(), 1);
    assert!(hit.event_ref.is_some());

    let mut q_all_err = base_query();
    let all_err = SearchEngine::new(&store.conn).search_tool_calls(&q_all_err).unwrap();
    assert_eq!(all_err.calls.len(), 2);
    assert_eq!(
        all_err.calls[0].next_same_tool,
        Some(NextSameTool { status: Some("success".into()), event_seq: 5 })
    );

    q_all_err.group_by = ToolCallGroupBy::Tool;
    let grouped_tool = SearchEngine::new(&store.conn).search_tool_calls(&q_all_err).unwrap();
    assert_eq!(grouped_tool.total_calls, Some(2));
    assert_eq!(grouped_tool.total_sessions, Some(1));
    assert_eq!(grouped_tool.tool_buckets.len(), 1);
    assert_eq!(grouped_tool.tool_buckets[0].tool, "exec_command");
    assert_eq!(grouped_tool.tool_buckets[0].count, 2);

    q_all_err.group_by = ToolCallGroupBy::Session;
    let grouped_session = SearchEngine::new(&store.conn).search_tool_calls(&q_all_err).unwrap();
    assert_eq!(grouped_session.session_buckets.len(), 1);
    assert_eq!(grouped_session.session_buckets[0].count, 2);
    assert!(grouped_session.session_buckets[0].latest_event_ref.is_some());
}

#[test]
fn status_any_query_stays_metadata_only_and_rejects_keywords_mode() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&sample_session("s1", "claude-code", "/repo", 1_000)).unwrap();
    let events = vec![
        raw_event(EventFixture {
            seq: 0,
            kind: "command",
            name: Some("Bash"),
            target: Some("git status"),
            status: None,
            summary: None,
            tool_call_id: Some("c1"),
            timestamp: 2_000,
            message_seq: Some(0),
        }),
        raw_event(EventFixture {
            seq: 1,
            kind: "tool_result",
            name: None,
            target: None,
            status: Some("success"),
            summary: Some("secret_body_only_token"),
            tool_call_id: Some("c1"),
            timestamp: 2_100,
            message_seq: Some(0),
        }),
    ];
    insert_events(&store, "s1", "claude-code", "native-s1", &events, 1);

    let mut q = base_query();
    q.status = ToolCallStatusFilter::Any;
    q.query = Some("secret_body_only_token".to_string());
    let meta_only = SearchEngine::new(&store.conn).search_tool_calls(&q).unwrap();
    assert_eq!(meta_only.search_scope, Some("metadata_only"));
    assert!(meta_only.calls.is_empty());

    q.query = Some("git status".to_string());
    let meta_hit = SearchEngine::new(&store.conn).search_tool_calls(&q).unwrap();
    assert_eq!(meta_hit.calls.len(), 1);

    q.query = Some("secret_body_only_token".to_string());
    q.session_ids = Some(vec!["s1".to_string()]);
    let scoped_payload = SearchEngine::new(&store.conn).search_tool_calls(&q).unwrap();
    assert_eq!(scoped_payload.search_scope, Some("payload"));
    assert_eq!(scoped_payload.calls.len(), 1);

    q.match_mode = MatchMode::Keywords;
    assert!(SearchEngine::new(&store.conn).search_tool_calls(&q).is_err());
}

#[test]
fn schema_v43_creates_partial_error_and_tool_call_indexes() {
    let store = Store::open_in_memory().unwrap();
    let indexes: Vec<String> = store
        .conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'index' AND tbl_name = 'session_events'
             ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(indexes.iter().any(|name| name == "idx_session_events_errors"));
    assert!(indexes.iter().any(|name| name == "idx_session_events_tool_call"));
}

#[test]
fn search_tool_calls_applies_excluded_session_id_even_with_session_ids_and_charges_raw_payload_bytes()
 {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&sample_session("s1", "codex", "/repo", 1_000)).unwrap();
    store.insert_session(&sample_session("s2", "codex", "/repo", 2_000)).unwrap();

    let mut ev1 = raw_event(EventFixture {
        seq: 0,
        kind: "tool_result",
        name: Some("bash"),
        status: Some("error"),
        target: Some("cmd1"),
        summary: Some("tiny err"),
        tool_call_id: Some("c1"),
        message_seq: None,
        timestamp: 1_100,
    });
    ev1.attrs_json = Some(format!("{{\"blob\":\"{}\"}}", "x".repeat(20_000)));
    insert_events(&store, "s1", "codex", "native-s1", &[ev1], 7);

    let ev2 = raw_event(EventFixture {
        seq: 0,
        kind: "tool_result",
        name: Some("bash"),
        status: Some("error"),
        target: Some("cmd2"),
        summary: Some("other err"),
        tool_call_id: Some("c2"),
        message_seq: None,
        timestamp: 2_100,
    });
    insert_events(&store, "s2", "codex", "native-s2", &[ev2], 7);

    let mut q = base_query();
    q.status = ToolCallStatusFilter::Error;
    q.session_ids = Some(vec!["s1".to_string(), "s2".to_string()]);
    q.excluded_session_id = Some("s1".to_string());
    let filtered = SearchEngine::new(&store.conn).search_tool_calls(&q).unwrap();
    assert_eq!(filtered.calls.len(), 1);
    assert_eq!(filtered.calls[0].session_id, "s2");

    let mut budget_q = base_query();
    budget_q.status = ToolCallStatusFilter::Error;
    budget_q.session_ids = Some(vec!["s1".to_string()]);
    budget_q.query = Some("no_match_token".to_string());
    let tight =
        RegexScanBudget { max_bytes: 1_024, max_duration: std::time::Duration::from_secs(5) };
    let budgeted =
        SearchEngine::new(&store.conn).search_tool_calls_with_budget(&budget_q, tight).unwrap();
    assert!(!budgeted.scan_complete);
    assert!(budgeted.calls.is_empty());
}

#[test]
fn status_any_includes_file_change_events_matching_status_filters() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&sample_session("s1", "codex", "/repo", 1_000)).unwrap();
    let events = vec![
        raw_event(EventFixture {
            seq: 0,
            kind: "file_change",
            name: Some("FileChange"),
            target: Some("src/lib.rs"),
            status: Some("success"),
            summary: Some("applied"),
            tool_call_id: None,
            timestamp: 2_000,
            message_seq: Some(0),
        }),
        raw_event(EventFixture {
            seq: 1,
            kind: "file_change",
            name: Some("FileChange"),
            target: Some("src/main.rs"),
            status: Some("error"),
            summary: Some("patch rejected"),
            tool_call_id: None,
            timestamp: 2_100,
            message_seq: Some(0),
        }),
    ];
    insert_events(&store, "s1", "codex", "native-s1", &events, 7);

    let mut q_err = base_query();
    q_err.status = ToolCallStatusFilter::Error;
    let errs = SearchEngine::new(&store.conn).search_tool_calls(&q_err).unwrap();
    assert_eq!(errs.calls.len(), 1);
    assert_eq!(errs.calls[0].tool, "FileChange");

    let mut q_any = base_query();
    q_any.status = ToolCallStatusFilter::Any;
    let any = SearchEngine::new(&store.conn).search_tool_calls(&q_any).unwrap();
    assert_eq!(any.calls.len(), 2);
    assert_eq!(any.calls[0].target.as_deref(), Some("src/main.rs"));
    assert_eq!(any.calls[1].target.as_deref(), Some("src/lib.rs"));
}

#[test]
fn clean_excerpt_unwraps_truncated_json_content_block_arrays() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&sample_session("s1", "codex", "/repo", 1_000)).unwrap();
    let truncated_codex = format!(
        r#"[{{"text":"Script completed\nWall time 0.6 seconds\nOutput:\n","type":"input_text"}},{{"text":"first \"quoted\" line\n{}…""#,
        "a".repeat(250)
    );
    let truncated_claude = format!(
        r#"[{{"type":"image","source":{{"type":"base64","data":"AAAA"}}}},{{"type":"text","text":"permission denied on /tmp/foo\n{}…"#,
        "b".repeat(250)
    );
    let non_text_truncated = r#"[{"id":1,"status":"ok"},{"id":2,"status":"pen…"#;
    let surrogate_truncated = r#"[{"type":"text","text":"before surrogate \uD83D…"#;
    let events = vec![
        raw_event(EventFixture {
            seq: 0,
            kind: "tool_result",
            name: Some("exec"),
            target: Some("cmd"),
            status: Some("success"),
            summary: Some(&truncated_codex),
            tool_call_id: Some("c1"),
            timestamp: 2_000,
            message_seq: None,
        }),
        raw_event(EventFixture {
            seq: 1,
            kind: "tool_result",
            name: Some("Read"),
            target: Some("/tmp/foo"),
            status: Some("error"),
            summary: Some(&truncated_claude),
            tool_call_id: Some("c2"),
            timestamp: 2_100,
            message_seq: None,
        }),
        raw_event(EventFixture {
            seq: 2,
            kind: "tool_result",
            name: Some("api"),
            target: Some("/items"),
            status: Some("error"),
            summary: Some(non_text_truncated),
            tool_call_id: Some("c3"),
            timestamp: 2_200,
            message_seq: None,
        }),
        raw_event(EventFixture {
            seq: 3,
            kind: "tool_result",
            name: Some("exec"),
            target: Some("emoji"),
            status: Some("success"),
            summary: Some(surrogate_truncated),
            tool_call_id: Some("c4"),
            timestamp: 2_300,
            message_seq: None,
        }),
    ];
    insert_events(&store, "s1", "codex", "native-s1", &events, 7);

    let mut q = base_query();
    q.status = ToolCallStatusFilter::Any;
    let out = SearchEngine::new(&store.conn).search_tool_calls(&q).unwrap();
    assert_eq!(out.calls.len(), 4);
    assert_eq!(out.calls[0].error_excerpt.as_deref(), Some("before surrogate"));
    assert_eq!(out.calls[1].error_excerpt.as_deref(), Some(non_text_truncated));
    let claude_excerpt = out.calls[2].error_excerpt.as_deref().unwrap();
    assert!(claude_excerpt.starts_with("permission denied on /tmp/foo\n"), "{claude_excerpt}");
    assert!(!claude_excerpt.contains("\"type\""));
    let codex_excerpt = out.calls[3].error_excerpt.as_deref().unwrap();
    assert!(codex_excerpt.starts_with("first \"quoted\" line\n"), "{codex_excerpt}");
    assert!(!codex_excerpt.contains("Wall time"));
    assert!(!codex_excerpt.contains("input_text"));
}

#[test]
fn error_excerpt_preserves_first_line_and_tail_while_success_stays_head_truncated() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&sample_session("s1", "antigravity", "/repo", 1_000)).unwrap();
    let long_err = format!(
        "Created At: 2026-12-22T09:24:05-08:00\nCompleted At: 2026-12-22T09:24:07-08:00\nCommand exited with code 1.\n\nCommand output:\n{}\nfatal: worktree has untracked files: exit status 128",
        "git fetch progress line\n".repeat(30)
    );
    let long_ok = format!(
        "Command exited with code 0.\nHEAD_MARKER {}\nTAIL_MARKER",
        "output line\n".repeat(30)
    );
    let events = vec![
        raw_event(EventFixture {
            seq: 0,
            kind: "tool_result",
            name: Some("run_command"),
            target: Some("gmc wt rm"),
            status: Some("error"),
            summary: Some(&long_err),
            tool_call_id: Some("c1"),
            timestamp: 2_000,
            message_seq: None,
        }),
        raw_event(EventFixture {
            seq: 1,
            kind: "tool_result",
            name: Some("run_command"),
            target: Some("cargo test"),
            status: Some("success"),
            summary: Some(&long_ok),
            tool_call_id: Some("c2"),
            timestamp: 2_100,
            message_seq: None,
        }),
    ];
    insert_events(&store, "s1", "antigravity", "native-s1", &events, 4);

    let mut q = base_query();
    q.status = ToolCallStatusFilter::Any;
    let out = SearchEngine::new(&store.conn).search_tool_calls(&q).unwrap();
    assert_eq!(out.calls.len(), 2);

    let ok_excerpt = out.calls[0].error_excerpt.as_deref().unwrap();
    assert!(ok_excerpt.contains("HEAD_MARKER"), "{ok_excerpt}");
    assert!(!ok_excerpt.contains("TAIL_MARKER"), "{ok_excerpt}");

    let err_excerpt = out.calls[1].error_excerpt.as_deref().unwrap();
    assert!(err_excerpt.chars().count() <= 200, "chars={}", err_excerpt.chars().count());
    assert!(err_excerpt.starts_with("Command exited with code 1.\n…\n"), "{err_excerpt}");
    assert!(
        err_excerpt.ends_with("fatal: worktree has untracked files: exit status 128"),
        "{err_excerpt}"
    );
}
