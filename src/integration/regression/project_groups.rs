use super::*;

#[test]
fn project_group_sql_matches_and_auto_expansion_cover_cross_org_repos() {
    use std::collections::BTreeMap;

    use crate::project_scope::{
        SessionScopeFields, expand_scope_with_groups, parse_project_groups,
    };

    let store = setup();
    let insert = |id: &str,
                  source_id: &str,
                  dir: &str,
                  remote: Option<&str>,
                  slug: Option<&str>,
                  name: Option<&str>| {
        let mut session = make_session(id, "codex", source_id, "Cross-repo group");
        session.directory = Some(dir.to_string());
        session.repo_remote = remote.map(str::to_string);
        session.repo_slug = slug.map(str::to_string);
        session.repo_name = name.map(str::to_string);
        let messages = vec![make_message(id, Role::User, "groupsearch token", 0)];
        store
            .persist_session_with_usage_and_events(&session, &messages, &[], None, &[], None)
            .unwrap();
    };

    insert(
        "s-recall",
        "recall-core",
        "/work/samzong/Recall",
        Some("github.com/samzong/Recall"),
        Some("samzong/Recall"),
        Some("Recall"),
    );
    insert(
        "s-team",
        "recall-team",
        "/work/recall-org/team",
        Some("github.com/recall-org/team"),
        Some("recall-org/team"),
        Some("team"),
    );
    insert(
        "s-gmc",
        "unrelated-gmc",
        "/work/samzong/gmc",
        Some("github.com/samzong/gmc"),
        Some("samzong/gmc"),
        Some("gmc"),
    );
    insert(
        "s-gw",
        "tokener-gw",
        "/work/acme/ai-gateway",
        Some("github.com/acme/ai-gateway"),
        Some("acme/ai-gateway"),
        Some("ai-gateway"),
    );
    insert("s-local", "local-dir", "/work/local-only/sub", None, None, None);

    let mut raw = BTreeMap::new();
    raw.insert(
        "recall".to_string(),
        vec!["samzong/Recall".to_string(), "recall-org/*".to_string()],
    );
    raw.insert(
        "tokener".to_string(),
        vec!["*/ai-gateway".to_string(), "/work/local-only".to_string()],
    );
    let groups = parse_project_groups(&raw).unwrap();

    let recall_scope = store.resolve_project_selector_with_groups("@recall", &groups).unwrap();
    assert_eq!(recall_scope.kind(), "group");
    assert_eq!(recall_scope.value(), Some("@recall"));
    assert_eq!(recall_scope.envelope()["group"]["name"], "recall");

    let engine = SearchEngine::new(&store.conn);
    let hits = engine.search("groupsearch", &SearchFilters::new(recall_scope.clone()), 10).unwrap();
    let mut hit_ids: Vec<String> = hits.into_iter().map(|r| r.session.source_id).collect();
    hit_ids.sort();
    assert_eq!(hit_ids, vec!["recall-core", "recall-team"]);

    let tokener_scope = store.resolve_project_selector_with_groups("tokener", &groups).unwrap();
    let tokener_hits =
        engine.search("groupsearch", &SearchFilters::new(tokener_scope.clone()), 10).unwrap();
    let mut tokener_ids: Vec<String> =
        tokener_hits.into_iter().map(|r| r.session.source_id).collect();
    tokener_ids.sort();
    assert_eq!(tokener_ids, vec!["local-dir", "tokener-gw"]);

    assert!(recall_scope.matches(SessionScopeFields {
        directory: Some("/work/recall-org/team"),
        repo_remote: Some("github.com/recall-org/team"),
        repo_slug: Some("recall-org/team"),
        repo_name: Some("team"),
    }));
    assert!(!recall_scope.matches(SessionScopeFields {
        directory: Some("/work/samzong/gmc"),
        repo_remote: Some("github.com/samzong/gmc"),
        repo_slug: Some("samzong/gmc"),
        repo_name: Some("gmc"),
    }));

    let base_repo = ProjectScope::Repository {
        filter: RepoFilter::Remote("github.com/samzong/Recall".to_string()),
        local_root: Some("/work/samzong/Recall".to_string()),
    };
    let expanded = expand_scope_with_groups(base_repo.clone(), &groups);
    assert_eq!(expanded.scope.kind(), "group");
    assert_eq!(expanded.scope.value(), Some("@recall"));
    assert!(expanded.ambiguous_groups.is_empty());
    assert!(expanded.scope.matches(SessionScopeFields {
        directory: Some("/work/samzong/Recall/nested"),
        repo_remote: None,
        repo_slug: None,
        repo_name: None,
    }));

    let mut bad_rel = BTreeMap::new();
    bad_rel.insert("bad".to_string(), vec!["./relative".to_string()]);
    let rel_err = parse_project_groups(&bad_rel).unwrap_err().to_string();
    assert!(rel_err.contains("relative path"), "{rel_err}");

    raw.insert("overlap".to_string(), vec!["samzong/Recall".to_string()]);
    let overlapping = parse_project_groups(&raw).unwrap();
    let ambiguous = expand_scope_with_groups(base_repo.clone(), &overlapping);
    assert_eq!(ambiguous.scope, base_repo);
    assert_eq!(ambiguous.ambiguous_groups, vec!["overlap".to_string(), "recall".to_string()]);

    let mut host_raw = BTreeMap::new();
    host_raw.insert(
        "ports".to_string(),
        vec![
            "https://github.com:8443/recall-org/*".to_string(),
            "http://localhost:3000/internal/*".to_string(),
        ],
    );
    let host_groups = parse_project_groups(&host_raw).unwrap();
    let host_scope = host_groups[0].to_scope();
    assert!(host_scope.matches(SessionScopeFields {
        directory: None,
        repo_remote: Some("github.com/recall-org/team"),
        repo_slug: Some("recall-org/team"),
        repo_name: Some("team"),
    }));
    assert!(host_scope.matches(SessionScopeFields {
        directory: None,
        repo_remote: Some("localhost/internal/tool"),
        repo_slug: Some("internal/tool"),
        repo_name: Some("tool"),
    }));
}

#[test]
fn team_federation_filters_hits_to_project_group_members() {
    use std::collections::BTreeMap;

    use crate::project_scope::parse_project_groups;
    use crate::team_federation::{TeamHit, filter_hits_for_scope};

    let mut raw = BTreeMap::new();
    raw.insert(
        "recall".to_string(),
        vec!["samzong/Recall".to_string(), "recall-org/*".to_string()],
    );
    let groups = parse_project_groups(&raw).unwrap();
    let scope = groups[0].to_scope();

    let hits = vec![
        TeamHit {
            session_id: "in-org".to_string(),
            source: "codex".to_string(),
            repo_remote: Some("github.com/recall-org/team".to_string()),
            ..TeamHit::default()
        },
        TeamHit {
            session_id: "outside".to_string(),
            source: "codex".to_string(),
            repo_remote: Some("github.com/samzong/gmc".to_string()),
            ..TeamHit::default()
        },
        TeamHit {
            session_id: "missing-remote".to_string(),
            source: "codex".to_string(),
            repo_remote: None,
            ..TeamHit::default()
        },
    ];

    let filtered = filter_hits_for_scope(&scope, hits);
    let ids: Vec<&str> = filtered.iter().map(|hit| hit.session_id.as_str()).collect();
    assert_eq!(ids, vec!["in-org"]);
}
