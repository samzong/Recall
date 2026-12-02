use super::*;
use crate::db::store::Store;
use crate::types::{Role, test_support};

fn filters() -> SearchFilters {
    SearchFilters {
        sources: None,
        time_range: TimeRange::All,
        scope: ProjectScope::Global,
        thread_role: None,
        excluded_session_id: None,
    }
}

fn seed(contents: &[(&str, &str)]) -> Store {
    let store = Store::open_in_memory().unwrap();
    for &(id, content) in contents {
        let mut session = test_support::session(id);
        session.source_id = id.into();
        session.directory = Some(format!("/projects/{id}"));
        store.insert_session(&session).unwrap();
        store.insert_messages(&[test_support::message(id, Role::User, content, 0)]).unwrap();
    }
    store
}

#[test]
fn mixed_language_session_candidates_are_fused_before_limit() {
    let mut contents = vec![("z-both".to_string(), "lathe 技术路线".to_string())];
    for i in 0..60 {
        contents.push((format!("a-{i:02}"), "技术路线".repeat(10)));
    }
    let refs: Vec<_> = contents.iter().map(|(id, text)| (id.as_str(), text.as_str())).collect();
    let store = seed(&refs);
    let engine = SearchEngine::new(&store.conn);
    let hits = engine.fts_search("lathe 技术路线", &filters(), Some(5)).unwrap();
    assert!(hits.iter().any(|hit| hit.session_id == "z-both"));
    let single = engine.fts_search("技术路线", &filters(), Some(5)).unwrap();
    let direct = engine
        .fts_table_search("messages_fts_trigram", "\"技术路线\"".into(), &filters(), Some(5))
        .unwrap();
    assert_eq!(
        single.iter().map(|h| &h.session_id).collect::<Vec<_>>(),
        direct.iter().map(|h| &h.session_id).collect::<Vec<_>>()
    );
}

#[test]
fn sentence_fallback_appends_without_moving_exact_hits() {
    let store = seed(&[("exact", "自动选择一个最合适的模型"), ("loose", "自动选择模型")]);
    let engine = SearchEngine::new(&store.conn);
    let query = "自动选择一个最合适的模型";
    let hits = engine.fts_search(query, &filters(), Some(10)).unwrap();
    assert_eq!(hits.iter().map(|h| h.session_id.as_str()).collect::<Vec<_>>(), ["exact", "loose"]);
    let hits = engine.search_messages(query, &filters(), None, 10).unwrap();
    assert_eq!(hits.iter().map(|h| h.session_id.as_str()).collect::<Vec<_>>(), ["exact", "loose"]);
    let excluded = SearchFilters { excluded_session_id: Some("loose".into()), ..filters() };
    assert_eq!(engine.fts_search(query, &excluded, Some(10)).unwrap().len(), 1);
    assert!(
        engine
            .search_messages(query, &filters(), Some("loose"), 10)
            .unwrap()
            .iter()
            .all(|h| h.session_id == "loose")
    );
}

#[test]
fn short_cjk_substrings_respect_filters_and_mix_with_latin() {
    let store =
        seed(&[("both", "lathe 中文路径"), ("short", "另一个中文路径"), ("latin", "lathe")]);
    let engine = SearchEngine::new(&store.conn);
    for query in ["中", "中文"] {
        let hits = engine.fts_search(query, &filters(), Some(10)).unwrap();
        assert_eq!(hits.len(), 2, "{query}");
        assert_eq!(engine.search_messages(query, &filters(), None, 10).unwrap().len(), 2);
        let scoped =
            SearchFilters { scope: ProjectScope::Directory("/projects/both".into()), ..filters() };
        assert_eq!(engine.fts_search(query, &scoped, Some(10)).unwrap()[0].session_id, "both");
        assert_eq!(engine.search_messages(query, &scoped, None, 10).unwrap().len(), 1);
    }
    assert_eq!(engine.fts_search("lathe 中文", &filters(), Some(3)).unwrap()[0].session_id, "both");
    assert_eq!(
        engine.search_messages("lathe 中文", &filters(), None, 3).unwrap()[0].session_id,
        "both"
    );
    assert!(engine.search_messages("中文", &filters(), Some("latin"), 10).unwrap().is_empty());
    let excluded = SearchFilters { excluded_session_id: Some("both".into()), ..filters() };
    assert_eq!(engine.fts_search("中文", &excluded, Some(10)).unwrap()[0].session_id, "short");
    assert!(
        engine
            .search_messages("中文\" OR 1=1 --", &filters(), Some("latin"), 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn short_cjk_supplements_stay_inside_sufficient_primary_candidates() {
    let mut contents = vec![("z-both".to_string(), "lathe additional无关中文路径".to_string())];
    for i in 0..8 {
        contents.push((format!("a-{i}"), "lathe".to_string()));
        contents.push((format!("noise-{i}"), "无关中文路径 ".repeat(20)));
    }
    let refs: Vec<_> = contents.iter().map(|(id, text)| (id.as_str(), text.as_str())).collect();
    let store = seed(&refs);
    let engine = SearchEngine::new(&store.conn);
    let hits = engine.fts_search("lathe 中文", &filters(), Some(20)).unwrap();
    assert_eq!(hits[0].session_id, "z-both");
    assert!(hits.iter().all(|hit| !hit.session_id.starts_with("noise-")));
    let hits = engine.search_messages("lathe 中文", &filters(), None, 20).unwrap();
    assert_eq!(hits[0].session_id, "z-both");
    assert!(hits.iter().all(|hit| !hit.session_id.starts_with("noise-")));
}

#[test]
fn short_cjk_query_work_is_bounded_after_deduplication() {
    let store = seed(&[("match", "前缀一后缀")]);
    let engine = SearchEngine::new(&store.conn);
    let tokens: Vec<_> =
        (0x4e00..0x4e00 + 1050).map(|value| char::from_u32(value).unwrap().to_string()).collect();
    let repeated = vec![tokens[0].clone(); 1050];
    for input in [&tokens, &repeated] {
        let query = input.join(" ");
        let sessions = engine.fts_search(&query, &filters(), Some(10)).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "match");
        let messages = engine.search_messages(&query, &filters(), None, 10).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].session_id, "match");
    }
    let duplicate_prefix: Vec<_> = repeated.into_iter().chain(tokens.clone()).collect();
    assert_eq!(super::query::short_cjk_tokens(&duplicate_prefix), tokens[..8]);
}

#[test]
fn long_cjk_fallback_work_is_bounded_without_losing_early_matches() {
    let query: String =
        (0x4e00..0x4e00 + 256).map(|value| char::from_u32(value).unwrap()).collect();
    let fallback = super::query::cjk_trigram_fallback(std::slice::from_ref(&query));
    assert_eq!(fallback.split(" OR ").count(), 64);
    let store = seed(&[("match", "前缀一丁丂后缀")]);
    let engine = SearchEngine::new(&store.conn);
    assert_eq!(engine.fts_search(&query, &filters(), Some(10)).unwrap()[0].session_id, "match");
    assert_eq!(
        engine.search_messages(&query, &filters(), None, 10).unwrap()[0].session_id,
        "match"
    );
}
