use super::*;
use crate::types::test_support::{message, session};
use std::time::{Duration, Instant};

#[test]
fn loading_does_not_create_html_preview() {
    crate::db::schema::register_sqlite_vec();
    let store = Store::open_in_memory().unwrap();
    let target = session("lazy");
    store.persist_session_with_usage(&target, &[], &[], Some(1)).unwrap();
    let mut state = ViewingState::default();
    assert!(state.load(target, &store));
    assert!(state.local_preview.is_none());
}

#[test]
fn preview_is_cached_until_reload_and_removed_on_drop() {
    crate::db::schema::register_sqlite_vec();
    let store = Store::open_in_memory().unwrap();
    let target = session("cached");
    store.persist_session_with_usage(&target, &[], &[], Some(1)).unwrap();
    let mut state = ViewingState::default();
    state.load(target.clone(), &store);
    state.ensure_preview();
    let first = state.local_preview.as_ref().unwrap().as_ref().unwrap().path().to_owned();
    assert!(first.exists());
    state.ensure_preview();
    assert_eq!(state.local_preview.as_ref().unwrap().as_ref().unwrap().path(), first);
    let messages = [message("cached", Role::User, "Updated transcript", 0)];
    store.persist_session_with_usage(&target, &messages, &[], Some(1)).unwrap();
    state.load(target, &store);
    assert!(state.local_preview.is_none());
    assert!(!first.exists());
    state.ensure_preview();
    let second = state.local_preview.as_ref().unwrap().as_ref().unwrap().path().to_owned();
    assert!(std::fs::read_to_string(&second).unwrap().contains("Updated transcript"));
    state.clear();
    assert!(second.exists());
    drop(state);
    assert!(!second.exists());
}

#[test]
fn stale_viewing_responses_require_request_and_session_identity() {
    crate::db::schema::register_sqlite_vec();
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
    crate::db::schema::register_sqlite_vec();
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
