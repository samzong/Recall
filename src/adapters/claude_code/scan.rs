use super::*;

#[derive(Clone)]
pub(in crate::adapters) enum SessionRoot {
    ConfigDir(PathBuf),
    ProjectsDir(PathBuf),
}

impl SessionRoot {
    fn indexes(&self) -> SessionIndexes {
        match self {
            Self::ConfigDir(dir) => load_session_indexes(dir),
            Self::ProjectsDir(_) => SessionIndexes::default(),
        }
    }

    fn entries(&self, indexes: &mut SessionIndexes) -> Vec<FileScanEntry> {
        let mut issues = Vec::new();
        self.entries_with_issues(indexes, &mut issues)
    }

    fn entries_with_issues(
        &self,
        indexes: &mut SessionIndexes,
        issues: &mut Vec<InventoryIssue>,
    ) -> Vec<FileScanEntry> {
        match self {
            Self::ConfigDir(dir) => {
                let mut entries = collect_project_entries_with_issues(dir, indexes, issues);
                entries.extend(collect_transcript_entries_with_issues(dir, issues));
                entries
            }
            Self::ProjectsDir(dir) => {
                collect_projects_root_entries_with_issues(dir, indexes, issues)
            }
        }
    }
}

pub(super) fn scan_claude_dirs(claude_dirs: &[PathBuf]) -> anyhow::Result<Vec<RawSession>> {
    scan_roots(
        &claude_dirs.iter().cloned().map(SessionRoot::ConfigDir).collect::<Vec<_>>(),
        "claude-code",
    )
}

pub(in crate::adapters) fn scan_roots(
    roots: &[SessionRoot],
    source: &str,
) -> anyhow::Result<Vec<RawSession>> {
    let mut sessions = Vec::new();
    let mut claimed = HashSet::new();
    for root in roots {
        let mut indexes = root.indexes();
        let mut entries = root.entries(&mut indexes);
        claim_session_entries(&mut entries, &mut claimed);
        for entry in entries {
            let Some(mtime_ms) = claude_entry_mtime_ms(&entry.stat_target) else {
                continue;
            };
            if let Some(raw) = parse_session_for_source(entry, mtime_ms, &indexes, true, source)? {
                sessions.push(raw);
            }
        }
    }
    Ok(sessions)
}

pub(super) fn scan_claude_dirs_for_sync(
    claude_dirs: &[PathBuf],
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    scan_roots_for_sync(
        &claude_dirs.iter().cloned().map(SessionRoot::ConfigDir).collect::<Vec<_>>(),
        context,
        since_ts,
        include_events,
        "claude-code",
    )
}

pub(in crate::adapters) fn scan_roots_for_sync_output(
    roots: &[SessionRoot],
    missing_roots: &[PathBuf],
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
    source: &str,
) -> anyhow::Result<SyncScanOutput> {
    if roots.is_empty() {
        return Ok(file_scan::reconcile::unavailable_scan_output(context));
    }
    let mut combined = SyncScanResult::default();
    let mut claimed = HashSet::new();
    let mut live_files = HashSet::new();
    let mut missing_subroots = Vec::new();
    let mut scanned_roots = Vec::with_capacity(roots.len());
    for root in roots {
        match root {
            SessionRoot::ConfigDir(dir) => {
                scanned_roots.push(dir.clone());
                for sub in ["projects", "transcripts"] {
                    let subdir = dir.join(sub);
                    if !subdir.exists() {
                        missing_subroots.push(subdir);
                    }
                }
            }
            SessionRoot::ProjectsDir(dir) => {
                scanned_roots.push(dir.clone());
                if !dir.exists() {
                    missing_subroots.push(dir.clone());
                }
            }
        }
    }
    let mut issues = file_scan::reconcile::missing_indexed_root_issues(context, missing_roots);
    issues.extend(file_scan::reconcile::missing_indexed_root_issues(context, &missing_subroots));
    context.scoped_force(force, || -> anyhow::Result<()> {
        for root in roots {
            let mut indexes = root.indexes();
            let mut entries = root.entries_with_issues(&mut indexes, &mut issues);
            claim_session_entries(&mut entries, &mut claimed);
            live_files.extend(entries.iter().map(|entry| entry.stat_target.clone()));
            combined.absorb(run_claude_file_scan(
                entries,
                &indexes,
                context,
                since_ts,
                include_events,
                source,
            )?);
        }
        Ok(())
    })?;
    let mut live = claimed;
    file_scan::reconcile::retain_live_indexed_paths(&mut live, context, &live_files);
    file_scan::reconcile::retain_outside_scanned_roots(&mut live, context, &scanned_roots);
    Ok(SyncScanOutput {
        scan: combined,
        reconcile: Some(file_scan::reconcile::build_reconcile_plan(live, issues)),
    })
}

pub(in crate::adapters) fn scan_roots_for_sync(
    roots: &[SessionRoot],
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    source: &str,
) -> anyhow::Result<SyncScanResult> {
    let mut combined = SyncScanResult::default();
    let mut claimed = HashSet::new();
    for root in roots {
        combined.absorb(scan_root_for_sync(
            root,
            context,
            since_ts,
            include_events,
            &mut claimed,
            source,
        )?);
    }
    Ok(combined)
}

fn parse_session_for_source(
    entry: FileScanEntry,
    mtime_ms: i64,
    indexes: &SessionIndexes,
    include_events: bool,
    source: &str,
) -> anyhow::Result<Option<RawSession>> {
    let mut raw = parse_claude_session_file(entry, mtime_ms, indexes, include_events)?;
    if let Some(raw) = &mut raw {
        if source != "claude-code" {
            for event in &mut raw.usage_events {
                event.provider = "unknown".to_string();
            }
        }
        for link in &mut raw.parent_links {
            link.source = source.to_string();
        }
    }
    Ok(raw)
}

fn claim_session_entries(entries: &mut Vec<FileScanEntry>, claimed: &mut HashSet<String>) {
    entries.retain(|entry| claimed.insert(entry.session_id.clone()));
}

pub(super) struct SessionMeta {
    pub(super) cwd: Option<String>,
    pub(super) started_at: Option<i64>,
    pub(super) entrypoint: Option<String>,
}

#[derive(Default)]
pub(super) struct SessionIndexes {
    pub(super) live: HashMap<String, SessionMeta>,
    pub(super) project_summaries: HashMap<String, String>,
}

pub(super) fn load_session_indexes(claude_dir: &Path) -> SessionIndexes {
    SessionIndexes { live: load_session_index(claude_dir), project_summaries: HashMap::new() }
}

pub(super) fn transcript_source_id(path: &Path) -> Option<String> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
pub(super) fn scan_for_sync_impl(
    claude_dir: &Path,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    scan_root_for_sync(
        &SessionRoot::ConfigDir(claude_dir.to_path_buf()),
        context,
        since_ts,
        include_events,
        &mut HashSet::new(),
        "claude-code",
    )
}

pub(super) fn claude_entry_mtime_ms(path: &Path) -> Option<i64> {
    let jsonl_ms = file_scan::stat_mtime_ms(path)?;
    if path.components().any(|c| c.as_os_str() == "subagents")
        && let Some(meta_ms) = file_scan::stat_mtime_ms(&path.with_extension("meta.json"))
    {
        return Some(jsonl_ms.max(meta_ms));
    }
    Some(jsonl_ms)
}

fn scan_root_for_sync(
    root: &SessionRoot,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    claimed: &mut HashSet<String>,
    source: &str,
) -> anyhow::Result<SyncScanResult> {
    let mut indexes = root.indexes();
    let mut entries = root.entries(&mut indexes);
    claim_session_entries(&mut entries, claimed);
    run_claude_file_scan(entries, &indexes, context, since_ts, include_events, source)
}

fn run_claude_file_scan(
    entries: Vec<FileScanEntry>,
    indexes: &SessionIndexes,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    source: &str,
) -> anyhow::Result<SyncScanResult> {
    file_scan::run_file_scan_with_options_and_mtime(
        context,
        since_ts,
        file_scan::FileScanOptions {
            stream_sessions: true,
            usage_parser_version: Some(USAGE_PARSER_VERSION),
            event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
            metadata_parser_version: include_events.then_some(METADATA_PARSER_VERSION),
        },
        entries,
        |entry| claude_entry_mtime_ms(&entry.stat_target),
        |entry, mtime_ms| {
            parse_session_for_source(entry, mtime_ms, indexes, include_events, source)
        },
    )
}

fn load_session_index(claude_dir: &Path) -> HashMap<String, SessionMeta> {
    let sessions_dir = claude_dir.join("sessions");
    let mut index = HashMap::new();
    if !sessions_dir.exists() {
        return index;
    }

    let entries = match fs::read_dir(&sessions_dir) {
        Ok(e) => e,
        Err(e) => {
            debug!("cannot read {}: {e}", sessions_dir.display());
            return index;
        }
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let v: Value = match serde_json::from_str(&content) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(session_id) = v.get("sessionId").and_then(|s| s.as_str()) {
            let meta = SessionMeta {
                cwd: v.get("cwd").and_then(|s| s.as_str()).map(|s| s.to_string()),
                started_at: v.get("startedAt").and_then(|s| s.as_i64()),
                entrypoint: v.get("entrypoint").and_then(|s| s.as_str()).map(|s| s.to_string()),
            };
            index.insert(session_id.to_string(), meta);
        }
    }
    index
}

#[cfg(test)]
pub(super) fn collect_project_entries(
    claude_dir: &Path,
    indexes: &mut SessionIndexes,
) -> Vec<FileScanEntry> {
    let mut issues = Vec::new();
    collect_project_entries_with_issues(claude_dir, indexes, &mut issues)
}

fn collect_project_entries_with_issues(
    claude_dir: &Path,
    indexes: &mut SessionIndexes,
    issues: &mut Vec<InventoryIssue>,
) -> Vec<FileScanEntry> {
    collect_projects_root_entries_with_issues(&claude_dir.join("projects"), indexes, issues)
}

fn collect_projects_root_entries_with_issues(
    projects_dir: &Path,
    indexes: &mut SessionIndexes,
    issues: &mut Vec<InventoryIssue>,
) -> Vec<FileScanEntry> {
    let project_dirs = match fs::read_dir(projects_dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return vec![],
        Err(e) => {
            debug!("cannot read {}: {e}", projects_dir.display());
            issues.push(InventoryIssue { path: projects_dir.to_path_buf(), category: e.kind() });
            return vec![];
        }
    };

    let mut entries = Vec::new();
    for project_entry in project_dirs {
        let project_entry = match project_entry {
            Ok(entry) => entry,
            Err(e) => {
                issues
                    .push(InventoryIssue { path: projects_dir.to_path_buf(), category: e.kind() });
                continue;
            }
        };
        let project_path = project_entry.path();
        let metadata = match fs::metadata(&project_path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                issues.push(InventoryIssue { path: project_path, category: e.kind() });
                continue;
            }
        };
        if !metadata.is_dir() {
            continue;
        }

        let dir_name = project_entry.file_name().to_string_lossy().to_string();
        let directory_hint = project_key_to_path(&dir_name);
        merge_project_session_summaries(&project_path, &mut indexes.project_summaries);

        for file_entry in WalkDir::new(&project_path) {
            let file_entry = match file_entry {
                Ok(entry) => entry,
                Err(e) => {
                    issues.push(InventoryIssue {
                        path: e.path().unwrap_or(&project_path).to_path_buf(),
                        category: e.io_error().map_or(std::io::ErrorKind::Other, |io| io.kind()),
                    });
                    continue;
                }
            };
            let file_path = file_entry.path();
            if file_path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            if !file_path.is_file() {
                continue;
            }
            let Some(session_id) = transcript_source_id(file_path) else {
                continue;
            };

            let meta_cwd = indexes.live.get(&session_id).and_then(|m| m.cwd.clone());
            let directory = meta_cwd.or_else(|| Some(directory_hint.clone()));

            entries.push(FileScanEntry {
                session_id,
                stat_target: file_path.to_path_buf(),
                directory,
            });
        }
    }

    entries
}

fn merge_project_session_summaries(
    project_path: &Path,
    project_summaries: &mut HashMap<String, String>,
) {
    let index_path = project_path.join("sessions-index.json");
    let content = match fs::read_to_string(&index_path) {
        Ok(content) => content,
        Err(_) => return,
    };
    let v: Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(err) => {
            debug!("failed to parse {}: {err}", index_path.display());
            return;
        }
    };
    let Some(entries) = v.get("entries").and_then(|entries| entries.as_array()) else {
        return;
    };
    for entry in entries {
        let Some(session_id) = entry.get("sessionId").and_then(|id| id.as_str()) else {
            continue;
        };
        let Some(summary) = entry
            .get("summary")
            .and_then(|summary| summary.as_str())
            .map(str::trim)
            .filter(|summary| !summary.is_empty())
        else {
            continue;
        };
        project_summaries.insert(session_id.to_string(), summary.to_string());
    }
}

fn collect_transcript_entries_with_issues(
    claude_dir: &Path,
    issues: &mut Vec<InventoryIssue>,
) -> Vec<FileScanEntry> {
    let transcripts_dir = claude_dir.join("transcripts");
    match fs::metadata(&transcripts_dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            issues.push(InventoryIssue {
                path: transcripts_dir,
                category: std::io::ErrorKind::Other,
            });
            return vec![];
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return vec![],
        Err(e) => {
            issues.push(InventoryIssue { path: transcripts_dir, category: e.kind() });
            return vec![];
        }
    }

    let mut entries = Vec::new();

    for entry in WalkDir::new(&transcripts_dir) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                issues.push(InventoryIssue {
                    path: e.path().unwrap_or(&transcripts_dir).to_path_buf(),
                    category: e.io_error().map_or(std::io::ErrorKind::Other, |io| io.kind()),
                });
                continue;
            }
        };
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let Some(session_id) = transcript_source_id(path) else {
            continue;
        };

        entries.push(FileScanEntry {
            session_id,
            stat_target: path.to_path_buf(),
            directory: None,
        });
    }

    entries
}

pub(super) fn parse_claude_session_file(
    entry: FileScanEntry,
    mtime_ms: i64,
    indexes: &SessionIndexes,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let mut parsed = match parse_conversation_jsonl(&entry.stat_target, mtime_ms, include_events) {
        Ok(parsed) => parsed,
        Err(e) => {
            debug!("failed to parse {}: {e}", entry.stat_target.display());
            return Ok(None);
        }
    };

    if parsed.messages.is_empty() && parsed.usage_events.is_empty() && parsed.events.is_empty() {
        return Ok(None);
    }

    let meta = indexes.live.get(&entry.session_id);
    let fallback_cwd = meta.and_then(|m| m.cwd.as_deref());
    for file in parsed.events.iter_mut().flat_map(|event| &mut event.files) {
        if file.cwd.is_none() && file.kind != FileEvidenceKind::Command {
            file.cwd = fallback_cwd.map(str::to_string);
        }
    }
    let started_at = first_timestamp(
        meta.and_then(|m| m.started_at),
        &parsed.messages,
        &parsed.usage_events,
        &parsed.events,
    )
    .unwrap_or(0);
    let directory =
        meta.and_then(|m| m.cwd.clone()).or_else(|| parsed.cwd.clone()).or(entry.directory);
    let entrypoint = meta.and_then(|m| m.entrypoint.clone());
    let source_file_path = entry.stat_target.to_str().map(|s| s.to_string());
    let duration_minutes = match (parsed.first_ts, parsed.last_ts) {
        (Some(first), Some(last)) if last >= first => Some(((last - first) / 60_000) as u32),
        _ => None,
    };
    let summary =
        parsed.summary.or_else(|| indexes.project_summaries.get(&entry.session_id).cloned());
    let (thread_role, parent_links) = claude_topology(
        &entry.stat_target,
        &entry.session_id,
        parsed.session_id.as_deref(),
        parsed.parent_agent_id.as_deref(),
    );
    Ok(Some(RawSession {
        source_id: entry.session_id,
        directory,
        started_at,
        updated_at: Some(mtime_ms),
        source_updated_at: None,
        entrypoint,
        messages: parsed.messages,
        usage_events: parsed.usage_events,
        excluded_codex_usage: Vec::new(),
        usage_parser_version: Some(USAGE_PARSER_VERSION),
        events: parsed.events,
        event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
        source_file_path,
        custom_title: parsed.custom_title,
        summary,
        duration_minutes,
        thread_role,
        parent_links,
        metadata_parser_version: Some(METADATA_PARSER_VERSION),
        refresh_session_metadata: false,
        refresh_session_on_metadata_backfill: true,
    }))
}

#[cfg(test)]
pub(crate) fn parse_conformance_fixture(claude_dir: &Path) -> anyhow::Result<Option<RawSession>> {
    let mut indexes = load_session_indexes(claude_dir);
    let Some(entry) = collect_project_entries(claude_dir, &mut indexes).into_iter().next() else {
        return Ok(None);
    };
    let Some(mtime_ms) = file_scan::stat_mtime_ms(&entry.stat_target) else {
        return Ok(None);
    };
    parse_claude_session_file(entry, mtime_ms, &indexes, true)
}

pub(super) fn project_key_to_path(key: &str) -> String {
    let key = key.strip_prefix('-').unwrap_or(key);
    let mut result = String::with_capacity(key.len() + 1);
    result.push('/');
    let mut chars = key.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '-' {
            if chars.peek() == Some(&'-') {
                chars.next();
                result.push_str("/.");
            } else {
                result.push('/');
            }
        } else {
            result.push(c);
        }
    }
    result
}
