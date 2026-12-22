#![deny(clippy::print_stdout)]

mod budget;
mod current_session;
mod discovery;
mod file_history;
mod input;
mod read_session;
mod team;

use budget::*;
use current_session::*;
use discovery::*;
use file_history::*;
use input::*;
use read_session::*;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig, Tool};
use rmcp::{
    ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router, transport::stdio,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::adapters;
use crate::db::message_store::{MessageRead, MessageWindow};
use crate::db::search::{
    FileHistoryCoverage, FileHistoryEvidence, FileHistoryQuery, FileHistoryTarget, SearchEngine,
    SearchFilters, SessionEventQuery, TimeRange,
};
use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::query::resolve_source_filter;
use crate::types::{EvidenceVisibility, Message, Session, SessionEventRecord};

const EXCERPT_CHAR_CAP: usize = 200;

const MISSING_INDEX: &str =
    "Recall index not found. Run `recall sync` in a terminal to create it, then retry.";
const EMPTY_INDEX: &str = "No sessions in the Recall index. Run `recall sync` in a terminal after using a supported coding agent.";
const SEARCH_EMPTY: &str = "No matching sessions.";
const SESSION_NOT_FOUND: &str = "Session not found.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum McpCapabilitiesFormat {
    Text,
    Json,
}

#[derive(Serialize)]
struct McpCapabilities {
    server: ServerConfig,
    tools: Vec<Tool>,
}

enum IndexState {
    Ready(Store),
    Unavailable { path: Option<PathBuf>, message: String },
}

#[derive(Clone)]
struct RecallMcp {
    index: Arc<Mutex<IndexState>>,
    team_read: Arc<tokio::sync::Mutex<()>>,
    current_session: CurrentSessionContext,
}

impl IndexState {
    fn open(db: Option<&Path>) -> Self {
        let path = match db {
            Some(path) => path.to_path_buf(),
            None => match Store::default_db_path() {
                Ok(path) => path,
                Err(error) => {
                    return Self::Unavailable { path: None, message: error.to_string() };
                }
            },
        };
        Self::open_path(path)
    }

    fn open_path(path: PathBuf) -> Self {
        if !path.exists() {
            let message = format!("{MISSING_INDEX} ({})", path.display());
            return Self::Unavailable { path: Some(path), message };
        }
        match Store::open_read_only_at(&path) {
            Ok(store) => Self::Ready(store),
            Err(error) => {
                let message = format!("Cannot open Recall index at {}: {error}", path.display());
                Self::Unavailable { path: Some(path), message }
            }
        }
    }

    fn ensure_open(&mut self) {
        let path = match self {
            Self::Ready(_) => return,
            Self::Unavailable { path: Some(path), .. } => path.clone(),
            Self::Unavailable { path: None, .. } => {
                *self = Self::open(None);
                return;
            }
        };
        *self = Self::open_path(path);
    }
}

pub(crate) fn run(db: Option<PathBuf>) -> Result<()> {
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build()?;
    runtime.block_on(serve(db))
}

#[expect(clippy::print_stdout, reason = "The capabilities CLI writes its report to stdout")]
pub(crate) fn run_capabilities(format: McpCapabilitiesFormat) -> Result<()> {
    let report = mcp_capabilities();
    match format {
        McpCapabilitiesFormat::Text => print!("{}", render_capabilities(&report)),
        McpCapabilitiesFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
    }
    Ok(())
}

async fn serve(db: Option<PathBuf>) -> Result<()> {
    let service = RecallMcp::new(db.as_deref()).serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}

#[tool_router]
impl RecallMcp {
    fn new(db: Option<&Path>) -> Self {
        Self {
            index: Arc::new(Mutex::new(IndexState::open(db))),
            team_read: Arc::default(),
            current_session: CurrentSessionContext::from_env(),
        }
    }

    #[tool(
        description = "Search past AI coding sessions across Claude Code, Codex, OpenCode, Cursor, and other indexed tools. Use when the user asks whether they have seen an error, made a decision, or solved a similar problem before. Pass a fresh invocation_nonce when the host does not expose a session ID. current_session.resolution is resolved only after exact Store verification; only then is that session excluded before ranking and limit. Unknown leaves results unchanged. Default calls fit within an 8800-byte UTF-8 response budget. Returns Recall session_id, source, optional project, title, optional matched excerpt, ISO-8601 timestamp, and optional host when multiple hosts exist.",
        annotations(
            title = "Search sessions",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    fn search_sessions(&self, Parameters(args): Parameters<SearchSessionsArgs>) -> CallToolResult {
        json_result(search_sessions_with_context(
            &lock_index(&self.index),
            &args,
            &self.current_session,
        ))
    }

    #[tool(
        description = "Search message text by keywords and return individual matches with session_id, source, optional project, title, seq, role, optional timestamp (Unix milliseconds), an excerpt around the match, and optional host when multiple hosts exist. Prefer this for specific historical evidence; use get_session with around_seq set to a returned seq for context. Limit defaults to 10, maximum 50, and default calls fit within an 8800-byte UTF-8 response budget. Pass project for project-scoped discovery and a fresh invocation_nonce for self-exclusion. Explicit session_id searches include that session even when it is the invoking session. Sequence anchors refer to the current index, not permanent source identities.",
        annotations(
            title = "Search messages",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    fn search_messages(&self, Parameters(args): Parameters<SearchMessagesArgs>) -> CallToolResult {
        json_result(
            search_message_matches(&lock_index(&self.index), &args, &self.current_session)
                .map_err(|message| serde_json::json!({"message": message, "matches": []})),
        )
    }

    #[tool(
        description = "Read indexed evidence with event_ref copied from file_history: returns lossless UTF-8 chunks, a continuation cursor, and a content digest. Default evidence_part=payload includes full indexed attrs and same-session related refs; concatenate data before parsing its JSON. For native Cursor before/after content, first read payload.related_event_refs and select the result event holding beforeContentId/afterContentId; content is opt-in and hash-verified. max_bytes defaults to 8800, maximum 65536. Each call has a 64 MiB read budget. Copy event_ref, evidence_part, session_id and cursor to continue. Read the returned discussion window separately. Without event_ref, Load one indexed session by Recall session_id. After search_messages, pass around_seq to read the matched message and its neighbors (default three before and after). Alternatively use inclusive from_seq/to_seq. These selectors cannot be combined with tail. Selected reads return up to 50 messages and 6000 Unicode content characters within an 8800-byte UTF-8 response budget, with first_message_byte_offset and next_cursor for lossless continuation. Resume using session_id and cursor without selectors; reindexing invalidates cursors. Without selectors, cursor, or max_chars, the legacy head/tail behavior follows. Use after search_sessions or list_recent_sessions when you need the conversation itself. Each message is truncated at 2000 characters; the combined message text is capped at 32000 bytes. Set include_events only when structured evidence is needed; it returns at most 50 events anchored to the returned message range plus unanchored events, caps each event string field at 200 characters and all event string fields at 10000 characters total, and never returns raw arguments, results, source paths, or parser internals. Returns metadata, including source-native source_session_id and the first_message_seq and last_message_seq represented by the response, plus messages as plain text in sequence order.",
        annotations(
            title = "Get session",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn get_session(
        &self,
        Parameters(args): Parameters<GetSessionArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        if args.event_ref.is_some() {
            return Ok(json_result(
                get_event_evidence(&lock_index(&self.index), &args)
                    .map_err(|message| serde_json::json!({"message":message})),
            ));
        }
        let local = get_session(&lock_index(&self.index), &args);
        let result = match local {
            Ok(detail) => Ok(detail),
            Err(SessionReadError::Failed(message)) => Err(message),
            Err(SessionReadError::Missing(message)) => {
                let permit = self.team_read.clone().lock_owned().await;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    team::session_detail(&args.session_id)
                })
                .await
                .ok()
                .flatten()
                .ok_or_else(|| match &*lock_index(&self.index) {
                    IndexState::Ready(store) if store_is_empty(store) => EMPTY_INDEX.to_string(),
                    _ => message,
                })
            }
        };
        Ok(json_result(result.map_err(|message| empty_detail(Some(message)))))
    }

    #[tool(
        description = "List the most recently active indexed sessions, newest first. Use to browse what the user has been working on when there is no search query. Pass a fresh invocation_nonce when the host does not expose a session ID. current_session.resolution is resolved only after exact Store verification; only then is that session excluded before ordering and limit. Unknown leaves results unchanged. Default calls fit within an 8800-byte UTF-8 response budget. Each hit has the same shape as search_sessions: Recall session_id, source, optional project, title, optional excerpt (summary when present), ISO-8601 timestamp, and optional host when multiple hosts exist.",
        annotations(
            title = "List recent sessions",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    fn list_recent_sessions(
        &self,
        Parameters(args): Parameters<ListRecentSessionsArgs>,
    ) -> CallToolResult {
        json_result(list_recent_sessions_with_context(
            &lock_index(&self.index),
            &args,
            &self.current_session,
        ))
    }

    #[tool(
        description = "Which indexed sessions touched a file. An event matches when its target equals the given path, or when either one ends with `/` or `\\` followed by the other, so relative and absolute forms of the same path find each other. Defaults to file_write and file_read events. Returns session id, source, optional project, title, kind, optional name, optional target, event_seq, optional truncated summary, optional event timestamp, and optional visibility and is_meta flags. Set target_project to explicitly use structured target-file evidence across session projects; it is mutually exclusive with project. This mode matches exact file identities, includes all evidence kinds by default, and returns evidence classifications, event_ref, tabular coverage ({columns, rows}) on the first page, and continuation. Repeated path fields inside evidence.files omit exact duplicates of event.project, event.target, or target_file fields while preserving cross-worktree differences. When Recall Team is active, first-page target_project responses may also include optional team_candidates for teammate sessions without local event_ref. Default calls fit within an 8800-byte UTF-8 response budget and set has_more and next_cursor when target_project trims events to fit. include_command_candidates and cursor require this mode. Command evidence and approval do not prove a write succeeded. Unknown event timestamps sort after known timestamps; ties use indexed event identity. Target-relevant changes invalidate continuation. No sync or native source-file read is performed.",
        annotations(
            title = "File history",
            read_only_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    fn file_history(&self, Parameters(args): Parameters<FileHistoryArgs>) -> CallToolResult {
        json_result(file_history(&lock_index(&self.index), &args))
    }
}

#[cfg(feature = "bench")]
pub(crate) struct GetSessionBenchmark {
    runtime: tokio::runtime::Runtime,
    server: RecallMcp,
    max_messages: u32,
    tail: bool,
}

#[cfg(feature = "bench")]
impl GetSessionBenchmark {
    pub(crate) fn new(store: Store, max_messages: u32, tail: bool) -> anyhow::Result<Self> {
        Ok(Self {
            runtime: tokio::runtime::Builder::new_current_thread().build()?,
            server: RecallMcp {
                index: Arc::new(Mutex::new(IndexState::Ready(store))),
                team_read: Arc::default(),
                current_session: CurrentSessionContext::default(),
            },
            max_messages,
            tail,
        })
    }

    pub(crate) fn run(&self) -> anyhow::Result<Vec<u8>> {
        let result =
            self.runtime.block_on(self.server.get_session(Parameters(GetSessionArgs {
                session_id: "claude-code:session-0".to_string(),
                max_messages: Some(self.max_messages),
                tail: self.tail,
                include_events: false,
                ..Default::default()
            })))?;
        Ok(serde_json::to_vec(&result)?)
    }
}

#[tool_handler]
impl ServerHandler for RecallMcp {
    fn get_info(&self) -> ServerConfig {
        mcp_server_info()
    }
}

fn mcp_server_info() -> ServerConfig {
    ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
        .with_server_info(Implementation::new("recall", env!("CARGO_PKG_VERSION")))
        .with_instructions(
            "Read-only memory over the local Recall session index. Search or list past coding sessions, look up which sessions touched a file, then fetch a session when you need the transcript. Discovery tools report whether the current session was resolved and excluded; pass a fresh invocation_nonce when the host provides no session identity. Unknown resolution never guesses or changes results. This server never writes, syncs, waits for transcripts, or mutates the index.",
        )
}

fn mcp_capabilities() -> McpCapabilities {
    McpCapabilities { server: mcp_server_info(), tools: RecallMcp::tool_router().list_all() }
}

fn render_capabilities(report: &McpCapabilities) -> String {
    let mut output = format!("Recall MCP {}\n", env!("CARGO_PKG_VERSION"));
    if let Some(instructions) = report.server.instructions.as_deref() {
        output.push_str(instructions);
        output.push('\n');
    }
    let capabilities = serde_json::to_value(&report.server.capabilities)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .map_or_default(|values| {
            values.into_iter().map(|(key, _)| key).collect::<Vec<_>>().join(", ")
        });
    if !capabilities.is_empty() {
        output.push_str("Capabilities: ");
        output.push_str(&capabilities);
        output.push('\n');
    }
    for tool in &report.tools {
        output.push('\n');
        output.push_str(tool.name.as_ref());
        output.push('\n');
        if let Some(description) = tool.description.as_deref() {
            output.push_str(description);
            output.push('\n');
        }
        let inputs = tool
            .input_schema
            .get("properties")
            .and_then(serde_json::Value::as_object)
            .map_or_default(|values| values.keys().cloned().collect::<Vec<_>>().join(", "));
        if !inputs.is_empty() {
            output.push_str("Inputs: ");
            output.push_str(&inputs);
            output.push('\n');
        }
    }
    output
}

fn lock_index(index: &Mutex<IndexState>) -> std::sync::MutexGuard<'_, IndexState> {
    let mut guard = index.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.ensure_open();
    guard
}

fn json_result(result: std::result::Result<impl Serialize, impl Serialize>) -> CallToolResult {
    match result {
        Ok(value) => CallToolResult::structured(to_json(value)),
        Err(value) => CallToolResult::structured_error(bound_error(to_json(value))),
    }
}

fn to_json(value: impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn empty_hits(message: impl Into<String>) -> HitList {
    HitList {
        message: Some(message.into()),
        hits: Vec::new(),
        current_session: CurrentSession::unknown(),
    }
}

fn empty_hits_with_current(message: impl Into<String>, current_session: CurrentSession) -> HitList {
    HitList { message: Some(message.into()), hits: Vec::new(), current_session }
}

#[cfg(test)]
fn search_sessions(
    index: &IndexState,
    args: &SearchSessionsArgs,
) -> std::result::Result<HitList, Box<HitList>> {
    search_sessions_with_context(index, args, &CurrentSessionContext::default())
}

fn search_sessions_with_context(
    index: &IndexState,
    args: &SearchSessionsArgs,
    context: &CurrentSessionContext,
) -> std::result::Result<HitList, Box<HitList>> {
    match index {
        IndexState::Unavailable { message, .. } => Err(Box::new(empty_hits(message.clone()))),
        IndexState::Ready(store) => {
            let current_session = context.resolve(store, args.invocation_nonce.as_deref());
            search_ready(store, args, &current_session)
                .map_err(|message| Box::new(empty_hits_with_current(message, current_session)))
        }
    }
}

#[derive(Serialize)]
struct MessageMatchList<'a> {
    matches: Vec<McpMessageMatch>,
    current_session: &'a CurrentSession,
    current_session_excluded: bool,
}

fn search_message_matches(
    index: &IndexState,
    args: &SearchMessagesArgs,
    context: &CurrentSessionContext,
) -> std::result::Result<Value, String> {
    let store = match index {
        IndexState::Ready(store) => store,
        IndexState::Unavailable { message, .. } => return Err(message.clone()),
    };
    let mut team_only = false;
    if let Some(id) = args.session_id.as_deref()
        && store.get_session_by_id(id).map_err(|e| e.to_string())?.is_none()
    {
        if !crate::team_federation::is_installed() {
            return Err(format!("{SESSION_NOT_FOUND} {id}"));
        }
        team_only = true;
    }
    let current = context.resolve(store, args.invocation_nonce.as_deref());
    let (scope, sources) = resolve_filters(store, args.project.as_deref(), args.source.as_deref())?;
    let filters = SearchFilters {
        sources,
        scope,
        time_range: TimeRange::All,
        thread_role: None,
        excluded_session_id: if args.session_id.is_none() {
            current.session_id.clone()
        } else {
            None
        },
    };
    let limit = clamp_limit(args.limit, SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX);
    let multi_host = index_has_multiple_hosts(store);
    let matches: Vec<McpMessageMatch> = if team_only {
        Vec::new()
    } else {
        SearchEngine::new(&store.conn)
            .search_messages(&args.query, &filters, args.session_id.as_deref(), limit)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|hit| McpMessageMatch {
                session_id: hit.session_id,
                source: hit.source,
                project: hit.project,
                title: hit.title,
                seq: hit.seq,
                role: hit.role,
                timestamp: hit.timestamp,
                excerpt: sanitize_lossy_text(&hit.excerpt),
                host: mcp_host_label(multi_host, &hit.locations),
                alternative_versions: hit.alternative_versions,
            })
            .collect()
    };
    let team_answer = crate::team_federation::search_messages(
        &args.query,
        args.session_id.as_deref(),
        u32::try_from(limit).unwrap_or(u32::MAX),
    );
    let team_hits = crate::team_federation::filter_hits_for_scope(&filters.scope, team_answer.hits);
    let team_matches = team::message_hits(team_hits);
    if team_only && team_matches.is_empty() {
        return Err(format!(
            "{SESSION_NOT_FOUND} {}",
            args.session_id.as_deref().unwrap_or_default()
        ));
    }
    let full_budget = inline_page_budget(args.limit, SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX);
    let reserved = team::serialized_len(&team_matches);
    let fit_local = |local_matches: Vec<McpMessageMatch>,
                     target: usize|
     -> Result<Vec<McpMessageMatch>, String> {
        let mut payload = MessageMatchList {
            matches: local_matches,
            current_session: &current,
            current_session_excluded: filters.excluded_session_id.is_some(),
        };
        if serde_json::to_vec(&payload).map_or(0, |bytes| bytes.len()) > target {
            let mut excerpts: Vec<String> =
                payload.matches.iter_mut().map(|hit| std::mem::take(&mut hit.excerpt)).collect();
            let mut skeleton = serde_json::to_vec(&payload).map_or(target, |bytes| bytes.len());
            if skeleton.saturating_add(4_400) > target {
                for hit in &mut payload.matches {
                    hit.title = truncate_json_bytes(&sanitize_lossy_text(&hit.title), 160);
                }
                skeleton = serde_json::to_vec(&payload).map_or(target, |bytes| bytes.len());
            }
            if skeleton > target {
                for hit in &mut payload.matches {
                    hit.title = truncate_json_bytes(&hit.title, 48);
                    if let Some(project) = hit.project.as_mut() {
                        *project = truncate_json_bytes(project, 96);
                    }
                }
                skeleton = serde_json::to_vec(&payload).map_or(target, |bytes| bytes.len());
            }
            water_fill_strings(&mut excerpts, target.saturating_sub(skeleton));
            for (hit, excerpt) in payload.matches.iter_mut().zip(excerpts) {
                hit.excerpt = excerpt;
            }
        }
        while payload.matches.len() > 1 && enforce_inline_budget(&payload, target).is_err() {
            payload.matches.pop();
        }
        enforce_inline_budget(&payload, target)?;
        Ok(payload.matches)
    };
    let fitted = if reserved > 0 {
        fit_local(matches.clone(), full_budget.saturating_sub(reserved))
            .or_else(|_| fit_local(matches, full_budget))?
    } else {
        fit_local(matches, full_budget)?
    };
    let mut payload = MessageMatchList {
        matches: fitted,
        current_session: &current,
        current_session_excluded: filters.excluded_session_id.is_some(),
    };
    let local_count = payload.matches.len();
    payload.matches.extend(team_matches);
    payload.matches.truncate(limit.max(local_count.min(1)));
    while payload.matches.len() > local_count
        && enforce_inline_budget(&payload, full_budget).is_err()
    {
        payload.matches.pop();
    }
    enforce_inline_budget(&payload, full_budget)?;
    serde_json::to_value(&payload).map_err(|e| e.to_string())
}

#[cfg(test)]
fn list_recent_sessions(
    index: &IndexState,
    args: &ListRecentSessionsArgs,
) -> std::result::Result<HitList, Box<HitList>> {
    list_recent_sessions_with_context(index, args, &CurrentSessionContext::default())
}

fn list_recent_sessions_with_context(
    index: &IndexState,
    args: &ListRecentSessionsArgs,
    context: &CurrentSessionContext,
) -> std::result::Result<HitList, Box<HitList>> {
    match index {
        IndexState::Unavailable { message, .. } => Err(Box::new(empty_hits(message.clone()))),
        IndexState::Ready(store) => {
            let current_session = context.resolve(store, args.invocation_nonce.as_deref());
            list_ready(store, args, &current_session)
                .map_err(|message| Box::new(empty_hits_with_current(message, current_session)))
        }
    }
}

fn file_history(
    index: &IndexState,
    args: &FileHistoryArgs,
) -> std::result::Result<EventList, Box<EventList>> {
    match index {
        IndexState::Unavailable { message, .. } => Err(Box::new(empty_events(message.clone()))),
        IndexState::Ready(store) => file_history_ready(store, args)
            .and_then(|list| {
                if args.limit.is_none() {
                    enforce_inline_budget(&list, MCP_INLINE_MAX_BYTES)?;
                }
                Ok(list)
            })
            .map_err(|message| Box::new(empty_events(message))),
    }
}

fn opt_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

#[derive(Debug)]
enum SessionReadError {
    Missing(String),
    Failed(String),
}

fn get_session(
    index: &IndexState,
    args: &GetSessionArgs,
) -> std::result::Result<SessionDetail, SessionReadError> {
    let store = match index {
        IndexState::Unavailable { message, .. } => {
            return Err(SessionReadError::Failed(message.clone()));
        }
        IndexState::Ready(store) => store,
    };
    if args.max_bytes.is_some() || args.evidence_part.is_some() {
        return Err(SessionReadError::Failed("evidence parameters require event_ref".into()));
    }
    let session = store
        .get_session_by_id(&args.session_id)
        .map_err(|error| SessionReadError::Failed(error.to_string()))?
        .ok_or_else(|| {
            SessionReadError::Missing(format!("{SESSION_NOT_FOUND} {}", args.session_id))
        })?;
    get_ready(store, args, &session).map_err(SessionReadError::Failed)
}

fn get_event_evidence(
    index: &IndexState,
    args: &GetSessionArgs,
) -> std::result::Result<crate::event_evidence::EvidencePage, String> {
    let store = match index {
        IndexState::Ready(store) => store,
        IndexState::Unavailable { message, .. } => return Err(message.clone()),
    };
    if args.tail
        || args.include_events
        || args.from_seq.is_some()
        || args.to_seq.is_some()
        || args.around_seq.is_some()
        || args.before.is_some()
        || args.after.is_some()
        || args.max_messages.is_some()
        || args.max_chars.is_some()
    {
        return Err(
            "event_ref cannot be combined with message selectors; read discussion separately"
                .into(),
        );
    }
    crate::event_evidence::read(
        store,
        &args.session_id,
        args.event_ref.as_deref().ok_or_else(|| "event_ref is required".to_string())?,
        args.evidence_part.unwrap_or_default(),
        args.cursor.as_deref(),
        args.max_bytes.map(|value| value as usize),
    )
    .map_err(|error| error.to_string())
}

fn resolve_filters(
    store: &Store,
    project: Option<&str>,
    source: Option<&str>,
) -> std::result::Result<(ProjectScope, Option<Vec<String>>), String> {
    let scope = match project.map(str::trim).filter(|value| !value.is_empty()) {
        Some(project) => {
            store.resolve_project_selector(project).map_err(|error| error.to_string())?
        }
        None => ProjectScope::Global,
    };
    let sources = resolve_source_filter(source, &adapters::source_labels())
        .map_err(|error| error.to_string())?;
    Ok((scope, sources))
}

fn store_is_empty(store: &Store) -> bool {
    store.stats().is_ok_and(|(sessions, _)| sessions == 0)
}

fn index_has_multiple_hosts(store: &Store) -> bool {
    store
        .conn
        .query_row("SELECT COUNT(*) > 1 FROM hosts", [], |row| row.get::<_, bool>(0))
        .unwrap_or(false)
}

fn mcp_host_label(multi_host: bool, locations: &[crate::host::Location]) -> Option<String> {
    if locations.is_empty() || (!multi_host && locations.len() <= 1) {
        return None;
    }
    Some(crate::host::label(locations))
}

fn session_hit(session: &Session, excerpt: Option<String>, multi_host: bool) -> SessionHit {
    SessionHit {
        session_id: session.id.clone(),
        source: session.source.clone(),
        project: session.directory.clone(),
        title: session_title(session),
        excerpt,
        timestamp: iso8601(session.started_at),
        host: mcp_host_label(multi_host, &session.locations),
        alternative_versions: session.alternative_versions,
    }
}

fn session_title(session: &Session) -> String {
    session
        .custom_title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or(session.title.as_str())
        .to_string()
}

fn iso8601(millis: i64) -> String {
    format!(
        "{:.3}",
        jiff::Timestamp::from_millisecond(millis).unwrap_or(jiff::Timestamp::UNIX_EPOCH)
    )
}

fn clamp_limit(limit: Option<u32>, default: u32, max: u32) -> usize {
    usize::try_from(limit.unwrap_or(default).clamp(1, max)).unwrap_or(max as usize)
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    if max_chars == 0 {
        return (String::new(), !text.is_empty());
    }
    let mut chars = text.chars();
    let kept: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_none() {
        (kept, false)
    } else if max_chars == 1 {
        ("…".to_string(), true)
    } else {
        let mut trimmed: String = kept.chars().take(max_chars - 1).collect();
        trimmed.push('…');
        (trimmed, true)
    }
}
