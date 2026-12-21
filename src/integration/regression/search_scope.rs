use super::*;

#[test]
fn search_with_directory_filter_respects_project_boundary() {
    let store = setup();
    let mut exact = make_session("s1", "codex", "raw1", "Exact project");
    exact.directory = Some("/tmp/project".to_string());
    let mut child = make_session("s2", "opencode", "raw2", "Child project path");
    child.directory = Some("/tmp/project/subdir".to_string());
    let mut sibling = make_session("s3", "claude-code", "raw3", "Sibling prefix");
    sibling.directory = Some("/tmp/project-sibling".to_string());
    let mut missing = make_session("s4", "gemini-cli", "raw4", "Missing directory");
    missing.directory = None;

    for session in [&exact, &child, &sibling, &missing] {
        store.insert_session(session).unwrap();
    }
    let messages = vec![
        make_message("s1", Role::User, "fix the parser", 0),
        make_message("s2", Role::User, "fix the parser", 0),
        make_message("s3", Role::User, "fix the parser", 0),
        make_message("s4", Role::User, "fix the parser", 0),
    ];
    store.insert_messages(&messages).unwrap();

    let engine = SearchEngine::new(&store.conn);
    let filters = SearchFilters::new(ProjectScope::Directory("/tmp/project".to_string()));
    let results = engine.search("parser", &filters, 10).unwrap();
    let mut ids: Vec<String> = results.into_iter().map(|result| result.session.id).collect();
    ids.sort();

    assert_eq!(ids, vec!["s1".to_string(), "s2".to_string()]);
}

#[test]
fn search_with_repo_filter_matches_sibling_worktrees() {
    let store = setup();
    let mut main = make_session("s1", "codex", "raw1", "Main worktree");
    main.directory = Some("/tmp/Recall".to_string());
    main.repo_remote = Some("github.com/samzong/Recall".to_string());
    main.repo_slug = Some("samzong/Recall".to_string());
    main.repo_name = Some("Recall".to_string());
    let mut sibling = make_session("s2", "opencode", "raw2", "Sibling worktree");
    sibling.directory = Some("/tmp/Recall--feature".to_string());
    sibling.repo_remote = Some("github.com/samzong/Recall".to_string());
    sibling.repo_slug = Some("samzong/Recall".to_string());
    sibling.repo_name = Some("Recall".to_string());
    let mut other = make_session("s3", "claude-code", "raw3", "Other repo");
    other.directory = Some("/tmp/other".to_string());
    other.repo_remote = Some("github.com/other/Recall".to_string());
    other.repo_slug = Some("other/Recall".to_string());
    other.repo_name = Some("Recall".to_string());

    for session in [&main, &sibling, &other] {
        store.insert_session(session).unwrap();
        store.insert_messages(&[make_message(&session.id, Role::User, "fix parser", 0)]).unwrap();
    }

    let engine = SearchEngine::new(&store.conn);
    let filters = SearchFilters {
        sources: None,
        time_range: TimeRange::All,
        scope: ProjectScope::Repository {
            filter: RepoFilter::Slug("samzong/Recall".to_string()),
            local_root: None,
        },
        thread_role: None,
        excluded_session_id: None,
    };
    let results = engine.search("parser", &filters, 10).unwrap();
    let mut ids: Vec<String> = results.into_iter().map(|result| result.session.id).collect();
    ids.sort();

    assert_eq!(ids, vec!["s1".to_string(), "s2".to_string()]);
}

#[test]
fn repo_name_filter_fails_when_ambiguous() {
    let store = setup();
    let mut first = make_session("s1", "codex", "raw1", "First");
    first.repo_slug = Some("samzong/Recall".to_string());
    first.repo_name = Some("Recall".to_string());
    let mut second = make_session("s2", "opencode", "raw2", "Second");
    second.repo_slug = Some("other/Recall".to_string());
    second.repo_name = Some("Recall".to_string());
    store.insert_session(&first).unwrap();
    store.insert_session(&second).unwrap();

    let err = store.resolve_scope(Some("Recall")).unwrap_err().to_string();
    assert!(err.contains("ambiguous"));
    assert!(err.contains("samzong/Recall"));
    assert!(err.contains("other/Recall"));
}

#[test]
fn project_filter_prefers_indexed_relative_directory() {
    let store = setup();
    let mut session = make_session("s1", "codex", "raw1", "Relative directory");
    session.directory = Some("samzong/Recall".to_string());
    store.insert_session(&session).unwrap();

    let scope = store.resolve_scope(Some("samzong/Recall")).unwrap().scope;

    assert_eq!(scope, ProjectScope::Directory("samzong/Recall".to_string()));
}

#[test]
fn repository_scope_reaches_local_checkout_without_repo_identity() {
    let store = setup();
    let mut indexed = make_session("s1", "codex", "raw1", "Backfilled");
    indexed.directory = Some("/repo/root".to_string());
    indexed.repo_remote = Some("github.com/samzong/Recall".to_string());
    let mut not_backfilled = make_session("s2", "codex", "raw2", "Missing identity");
    not_backfilled.directory = Some("/repo/root/nested".to_string());
    let mut other = make_session("s3", "codex", "raw3", "Other repo");
    other.directory = Some("/elsewhere".to_string());
    for session in [&indexed, &not_backfilled, &other] {
        store.insert_session(session).unwrap();
    }

    let scope = ProjectScope::Repository {
        filter: RepoFilter::Remote("github.com/samzong/Recall".to_string()),
        local_root: Some("/repo/root".to_string()),
    };
    let mut ids = store
        .list_recent_sessions_for_search_scope(None, TimeRange::All, &scope, None, 10)
        .unwrap()
        .into_iter()
        .map(|session| session.source_id)
        .collect::<Vec<_>>();
    ids.sort();

    assert_eq!(ids, vec!["raw1".to_string(), "raw2".to_string()]);
}

#[test]
fn scope_predicate_matches_sql_and_rust_paths() {
    let store = setup();
    let fixtures = [
        ("raw1", Some("/repo/root"), Some("github.com/samzong/Recall"), Some("samzong/Recall")),
        (
            "raw2",
            Some("/repo/root/nested"),
            Some("github.com/samzong/Recall"),
            Some("samzong/Recall"),
        ),
        ("raw3", Some("/repo/worktree"), Some("github.com/samzong/Recall"), Some("samzong/Recall")),
        ("raw4", Some("/repo/rootless"), None, None),
        ("raw5", Some("/elsewhere"), Some("github.com/other/Repo"), Some("other/Repo")),
        ("raw6", None, None, None),
        ("raw7", Some("/work/foo_bar/child"), None, None),
        ("raw8", Some("/work/fooXbar/child"), None, None),
        ("raw9", Some("/work/100%/child"), None, None),
        ("raw10", Some("/work/100X/child"), None, None),
        ("raw11", Some(r"C:\\repo"), None, None),
        ("raw12", Some(r"C:\\repo\\child"), None, None),
        ("raw13", Some(r"C:\\repository\\child"), None, None),
    ];
    for (index, (source_id, directory, remote, slug)) in fixtures.iter().enumerate() {
        let mut session = make_session(&format!("s{index}"), "codex", source_id, "Fixture");
        session.directory = directory.map(str::to_string);
        session.repo_remote = remote.map(str::to_string);
        session.repo_slug = slug.map(str::to_string);
        session.repo_name = slug.map(|slug| slug.rsplit('/').next().unwrap().to_string());
        store.insert_session(&session).unwrap();
    }

    let scopes = [
        ProjectScope::Global,
        ProjectScope::Directory("/repo/root".to_string()),
        ProjectScope::Directory("/repo/root/".to_string()),
        ProjectScope::Directory("/repo".to_string()),
        ProjectScope::Repository {
            filter: RepoFilter::Remote("github.com/samzong/Recall".to_string()),
            local_root: None,
        },
        ProjectScope::Repository {
            filter: RepoFilter::Remote("github.com/samzong/Recall".to_string()),
            local_root: Some("/repo/rootless".to_string()),
        },
        ProjectScope::Repository {
            filter: RepoFilter::Slug("samzong/Recall".to_string()),
            local_root: None,
        },
        ProjectScope::Directory("/work/foo_bar".to_string()),
        ProjectScope::Directory("/work/100%".to_string()),
        ProjectScope::Directory(r"C:\\repo".to_string()),
        ProjectScope::Directory(r"C:\\repo\\".to_string()),
    ];

    for scope in scopes {
        let mut sql_ids = store
            .list_recent_sessions_for_search_scope(None, TimeRange::All, &scope, None, 100)
            .unwrap()
            .into_iter()
            .map(|session| session.source_id)
            .collect::<Vec<_>>();
        sql_ids.sort();

        let mut rust_ids = fixtures
            .iter()
            .filter(|(_, directory, remote, slug)| {
                scope.matches(SessionScopeFields {
                    directory: *directory,
                    repo_remote: *remote,
                    repo_slug: *slug,
                    repo_name: slug.map(|slug| slug.rsplit('/').next().unwrap()),
                })
            })
            .map(|(source_id, ..)| source_id.to_string())
            .collect::<Vec<_>>();
        rust_ids.sort();

        assert_eq!(sql_ids, rust_ids, "scope {scope:?} disagrees between SQL and Rust");

        let expected: Option<&[&str]> = match &scope {
            ProjectScope::Directory(directory) if directory == "/work/foo_bar" => Some(&["raw7"]),
            ProjectScope::Directory(directory) if directory == "/work/100%" => Some(&["raw9"]),
            ProjectScope::Directory(directory) if directory == r"C:\\repo" => {
                Some(&["raw11", "raw12"])
            }
            _ => None,
        };
        if let Some(expected) = expected {
            assert_eq!(sql_ids, expected, "scope {scope:?} matched the wrong sessions");
        }
    }
}

#[test]
fn project_filter_all_selects_global_scope() {
    let store = setup();
    let mut session = make_session("s1", "codex", "raw1", "Indexed");
    session.repo_slug = Some("samzong/Recall".to_string());
    session.repo_name = Some("Recall".to_string());
    store.insert_session(&session).unwrap();

    assert_eq!(store.resolve_scope(Some("all")).unwrap().scope, ProjectScope::Global);
}

#[test]
fn project_filter_reports_unknown_name_instead_of_matching_nothing() {
    let store = setup();
    store.insert_session(&make_session("s1", "codex", "raw1", "Indexed")).unwrap();

    let err = store.resolve_scope(Some("Unindexed")).unwrap_err().to_string();

    assert!(err.contains("no indexed project matches"), "{err}");
}

#[test]
fn repo_name_filter_keeps_working_without_indexed_slug() {
    let store = setup();
    let mut session = make_session("s1", "codex", "raw1", "Imported");
    session.repo_name = Some("Recall".to_string());
    store.insert_session(&session).unwrap();

    assert_eq!(
        store.resolve_scope(Some("Recall")).unwrap().scope,
        ProjectScope::Repository {
            filter: RepoFilter::Name("Recall".to_string()),
            local_root: None,
        }
    );
}

#[test]
fn search_filters_by_thread_role_in_sql() {
    use crate::db::search::ThreadRoleFilter;
    use crate::db::store::SessionTopologyWrite;
    use crate::types::ThreadRole;

    let store = setup();
    let persist = |id: &str, source_id: &str, role: ThreadRole| {
        let session = make_session(id, "codex", source_id, "Topology search");
        let messages = vec![make_message(id, Role::User, "cloudflare deploy token", 0)];
        store
            .persist_session_with_usage_and_events_with_topology(
                &session,
                &messages,
                &[],
                None,
                &[],
                None,
                &SessionTopologyWrite {
                    thread_role: Some(role),
                    parents: &[],
                    parser_version: Some(1),
                },
            )
            .unwrap();
    };
    persist("p", "primary-src", ThreadRole::Primary);
    persist("s", "sub-src", ThreadRole::Subagent);

    let engine = SearchEngine::new(&store.conn);
    let filter =
        |thread_role| SearchFilters { thread_role, ..SearchFilters::new(ProjectScope::Global) };
    let source_ids = |results: Vec<crate::types::SearchResult>| {
        let mut ids = results.into_iter().map(|r| r.session.source_id).collect::<Vec<_>>();
        ids.sort();
        ids
    };

    let all = engine.search("cloudflare", &filter(None), 10).unwrap();
    assert_eq!(source_ids(all), vec!["primary-src".to_string(), "sub-src".to_string()]);

    let subs = engine.search("cloudflare", &filter(Some(ThreadRoleFilter::Subagent)), 10).unwrap();
    assert_eq!(source_ids(subs), vec!["sub-src".to_string()]);

    let prims = engine.search("cloudflare", &filter(Some(ThreadRoleFilter::Primary)), 10).unwrap();
    assert_eq!(source_ids(prims), vec!["primary-src".to_string()]);
}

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
    assert_eq!(expanded.scope, recall_scope);
    assert!(expanded.ambiguous_groups.is_empty());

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
