use super::*;
use crate::types::test_support::{message, session};
use std::time::{Duration, Instant};

#[test]
fn loading_does_not_create_html_preview() {
    let store = Store::open_in_memory().unwrap();
    let target = session("lazy");
    store.persist_session_with_usage(&target, &[], &[], Some(1)).unwrap();
    let mut state = ViewingState::default();
    assert!(state.load(target, &store));
    assert!(state.local_preview.is_none());
}

#[test]
fn preview_is_cached_until_reload_and_removed_on_drop() {
    let store = Store::open_in_memory().unwrap();
    let target = session("cached");
    store.persist_session_with_usage(&target, &[], &[], Some(1)).unwrap();
    let mut state = ViewingState::default();
    state.load(target.clone(), &store);
    state.ensure_preview(&store);
    let first = state.local_preview.as_ref().unwrap().as_ref().unwrap().path().to_owned();
    assert!(first.exists());
    state.ensure_preview(&store);
    assert_eq!(state.local_preview.as_ref().unwrap().as_ref().unwrap().path(), first);
    let messages = [message("cached", Role::User, "Updated transcript", 0)];
    store.persist_session_with_usage(&target, &messages, &[], Some(1)).unwrap();
    state.load(target, &store);
    assert!(state.local_preview.is_none());
    assert!(!first.exists());
    state.ensure_preview(&store);
    let second = state.local_preview.as_ref().unwrap().as_ref().unwrap().path().to_owned();
    assert!(std::fs::read_to_string(&second).unwrap().contains("Updated transcript"));
    state.clear();
    assert!(second.exists());
    drop(state);
    assert!(!second.exists());
}

#[test]
fn stale_viewing_responses_require_request_and_session_identity() {
    let store = Store::open_in_memory().unwrap();
    let mut state = ViewingState {
        request_id: 2,
        loading: true,
        pending_session: Some(session("current")),
        ..Default::default()
    };
    for (id, target) in [(1, "current"), (2, "other")] {
        assert!(!state.apply_viewing_response(
            ViewingResponse { id, session_id: target.into(), result: Err("stale".into()) },
            &store,
        ));
        assert!(state.loading);
        assert!(state.load_error.is_none());
    }
    let data = ViewingData::load(&store, session("current")).unwrap();
    assert!(state.apply_viewing_response(
        ViewingResponse { id: 2, session_id: "current".into(), result: Ok(data) },
        &store,
    ));
    assert!(!state.loading);
    state.clear();
    state.pending_session = Some(session("current"));
    state.loading = true;
    state.apply_viewing_response(
        ViewingResponse { id: 2, session_id: "current".into(), result: Err("exited".into()) },
        &store,
    );
    assert!(state.load_error.is_none());
}

fn wait(state: &mut ViewingState, store: &Store) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.loading && Instant::now() < deadline {
        state.poll_viewing(store);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!state.loading);
    assert!(state.load_error.is_none(), "{:?}", state.load_error);
}

#[test]
fn file_backed_load_restores_search_navigation_and_reload_position() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_at(&dir.path().join("recall.db")).unwrap();
    let parent = session("parent");
    let child = session("child");
    let messages = [
        message("parent", Role::User, "First", 0),
        message("parent", Role::Assistant, "Needle", 1),
    ];
    store.persist_session_with_usage(&parent, &messages, &[], Some(1)).unwrap();
    store.persist_session_with_usage(&child, &[], &[], Some(1)).unwrap();
    let mut state = ViewingState { search_query: "needle".into(), ..Default::default() };
    assert!(state.load(parent.clone(), &store));
    assert!(state.loading);
    assert!(state.messages.is_empty());
    assert!(state.session.is_none());
    wait(&mut state, &store);
    assert_eq!(state.matches, vec![1]);
    assert_eq!(state.selected_msg, 1);
    assert!(state.local_preview.is_none());
    state.children = vec![child];
    let area = ratatui::layout::Rect::new(0, 0, 80, 20);
    assert!(state.open_child(&store, area));
    assert!(state.loading);
    assert!(state.messages.is_empty());
    assert!(state.back(&store, area));
    wait(&mut state, &store);
    assert_eq!(state.session.as_ref().unwrap().id, "parent");
    assert_eq!(state.selected_msg, 1);
    state.reload(parent, &store, 0, 4);
    wait(&mut state, &store);
    assert_eq!(state.selected_msg, 0);
    assert_eq!(state.scroll_offset, 4);
}

#[test]
fn viewing_preview_renders_related_bundle_with_active_subagent() {
    use crate::db::store::SessionTopologyWrite;
    use crate::types::{ParentLink, ParentRelation, ThreadRole};

    let store = Store::open_in_memory().unwrap();
    let mut root = session("root-src");
    root.id = "root-1".into();
    root.title = "Primary Thread".into();
    root.message_count = 1;

    let mut child = session("child-src");
    child.id = "child-1".into();
    child.title = "Subagent Task".into();
    child.message_count = 1;

    store
        .persist_session_with_usage_and_events_with_topology(
            &root,
            &[message("root-1", Role::User, "root prompt", 0)],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Primary),
                parents: &[],
                parser_version: Some(1),
            },
        )
        .unwrap();
    store
        .persist_session_with_usage_and_events_with_topology(
            &child,
            &[message("child-1", Role::User, "child prompt", 0)],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Subagent),
                parents: &[ParentLink {
                    relation: ParentRelation::Spawn,
                    source: root.source.clone(),
                    source_id: root.source_id.clone(),
                }],
                parser_version: Some(1),
            },
        )
        .unwrap();

    let mut state = ViewingState::default();
    state.load(child, &store);
    state.ensure_preview(&store);
    let html =
        std::fs::read_to_string(state.local_preview.as_ref().unwrap().as_ref().unwrap().path())
            .unwrap();
    assert!(html.contains("<meta name=\"recall-session-count\" content=\"2\">"));
    assert!(html.contains("class=\"session-panel is-active\" id=\"panel-s1\""));
    assert!(html.contains("root prompt"));
    assert!(html.contains("child prompt"));

    let mut solo_root = session("solo-root-src");
    solo_root.id = "solo-root".into();
    solo_root.message_count = 1;
    let mut empty_child = session("empty-child-src");
    empty_child.id = "empty-child".into();
    empty_child.message_count = 0;
    store
        .persist_session_with_usage_and_events_with_topology(
            &solo_root,
            &[message("solo-root", Role::User, "solo prompt", 0)],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Primary),
                parents: &[],
                parser_version: Some(1),
            },
        )
        .unwrap();
    store
        .persist_session_with_usage_and_events_with_topology(
            &empty_child,
            &[],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Subagent),
                parents: &[ParentLink {
                    relation: ParentRelation::Spawn,
                    source: solo_root.source.clone(),
                    source_id: solo_root.source_id.clone(),
                }],
                parser_version: Some(1),
            },
        )
        .unwrap();
    state.load(solo_root, &store);
    state.ensure_preview(&store);
    let solo_html =
        std::fs::read_to_string(state.local_preview.as_ref().unwrap().as_ref().unwrap().path())
            .unwrap();
    assert!(!solo_html.contains("recall-session-count"));
    assert!(solo_html.contains("solo prompt"));
}
