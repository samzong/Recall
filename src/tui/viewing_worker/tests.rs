use super::*;
use crate::db::store::SessionTopologyWrite;
use crate::types::test_support::{message, session, session_event, usage_event};
use crate::types::{ParentLink, ParentRelation, Role, ThreadRole};
use std::time::Duration;

#[test]
fn file_backed_worker_loads_transcript_events_and_topology_read_only() {
    crate::db::schema::register_sqlite_vec();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("recall.db");
    let store = Store::open_at(&path).unwrap();
    let parent = session("parent");
    let child = session("child");
    store.persist_session_with_usage(&parent, &[], &[], Some(1)).unwrap();
    let link = ParentLink {
        relation: ParentRelation::Spawn,
        source: parent.source.clone(),
        source_id: parent.source_id.clone(),
    };
    store
        .persist_session_with_usage_and_events_with_topology(
            &child,
            &[message("child", Role::User, "Hello\nWORLD", 0)],
            &[usage_event("one")],
            Some(1),
            &[session_event("tool_call")],
            Some(1),
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Subagent),
                parents: &[link],
                parser_version: Some(1),
            },
        )
        .unwrap();
    let worker = ViewingWorker::spawn(path.clone());
    for (id, target) in [(1, child), (2, parent)] {
        assert!(worker.refresh(ViewingRequest { id, session: target.clone() }));
        let response = worker.response_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(response.id, id);
        assert_eq!(response.session_id, target.id);
        let data = response.result.unwrap();
        if id == 1 {
            assert_eq!(data.messages[0].content, "Hello\nWORLD");
            assert_eq!(data.lines[0][1].lower, "world");
            assert_eq!(data.events.len(), 1);
            assert_eq!(data.usage_events.len(), 1);
            assert_eq!(data.summary.total_messages, 1);
            assert_eq!(data.lineage.role, Some(ThreadRole::Subagent));
            assert!(data.lineage.parents[0].indexed);
        } else {
            assert_eq!(data.children[0].id, "child");
        }
    }
    let read_only = Store::open_read_only_at(&path).unwrap();
    assert!(read_only.conn.execute("DELETE FROM sessions", []).is_err());
}
