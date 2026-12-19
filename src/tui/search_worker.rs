use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;

use crate::db::search::{SearchEngine, SearchFilters};
use crate::db::store::Store;
use crate::types::SearchResult;

const SEARCH_LIMIT: usize = 200;

pub(crate) struct SearchRequest {
    pub(crate) id: u64,
    pub(crate) query: String,
    pub(crate) filters: SearchFilters,
}

pub(crate) struct SearchResponse {
    pub(crate) id: u64,
    pub(crate) query: String,
    pub(crate) result: Result<Vec<SearchResult>, String>,
    pub(crate) preserve_selection: bool,
}

pub(crate) struct SearchWorker {
    interrupt: Arc<OnceLock<rusqlite::InterruptHandle>>,
    request_tx: Sender<SearchRequest>,
    response_rx: Receiver<SearchResponse>,
}

impl SearchWorker {
    pub(crate) fn spawn() -> Self {
        let (request_tx, request_rx) = mpsc::channel();
        let (response_tx, response_rx) = mpsc::channel();

        let interrupt = Arc::new(OnceLock::new());
        let worker_interrupt = Arc::clone(&interrupt);
        thread::spawn(move || run_worker(request_rx, response_tx, worker_interrupt));

        Self { interrupt, request_tx, response_rx }
    }

    pub(crate) fn search(&self, request: SearchRequest) -> bool {
        if let Some(handle) = self.interrupt.get() {
            handle.interrupt();
        }
        self.request_tx.send(request).is_ok()
    }

    pub(crate) fn try_recv(&self) -> Option<SearchResponse> {
        self.response_rx.try_recv().ok()
    }
}

fn run_worker(
    request_rx: Receiver<SearchRequest>,
    response_tx: Sender<SearchResponse>,
    interrupt: Arc<OnceLock<rusqlite::InterruptHandle>>,
) {
    let store = match Store::default_db_path().and_then(|path| Store::open_at(&path)) {
        Ok(store) => store,
        Err(err) => {
            while let Ok(request) = request_rx.recv() {
                send_error(&response_tx, request, format!("Search error: {err}"));
            }
            return;
        }
    };

    interrupt.get_or_init(|| store.conn.get_interrupt_handle());
    let engine = SearchEngine::new(&store.conn);
    let mut pending: Option<SearchRequest> = None;

    loop {
        let mut request = match pending.take() {
            Some(request) => request,
            None => match request_rx.recv() {
                Ok(request) => request,
                Err(_) => break,
            },
        };
        while let Ok(next) = request_rx.try_recv() {
            request = next;
        }

        let local = run_request(&store, &engine, &request);
        let local_view = local.as_ref().ok().map(|results| clone_results(results));
        send_result(&response_tx, &request, local, false);

        let Some(local_results) = local_view else { continue };
        if !crate::team_federation::is_installed() {
            continue;
        }
        let repo_hint =
            crate::team_federation::scope_repo_remote(&request.filters.scope).map(str::to_string);
        let answer = if request.query.trim().is_empty() {
            crate::team_federation::list_sessions(repo_hint.as_deref(), SEARCH_LIMIT as u32)
        } else {
            crate::team_federation::search_sessions(
                &request.query,
                None,
                repo_hint.as_deref(),
                SEARCH_LIMIT as u32,
            )
        };
        if let Ok(next) = request_rx.try_recv() {
            pending = Some(next);
            continue;
        }
        let local_ids: Vec<&str> =
            local_results.iter().map(|result| result.session.id.as_str()).collect();
        let unseen = crate::team_federation::merge_unseen(&local_ids, answer.hits);
        if unseen.is_empty() {
            continue;
        }
        let team_results: Vec<SearchResult> = unseen
            .iter()
            .map(|hit| SearchResult { session: hit.to_session(), snippet: hit.excerpt.clone() })
            .collect();
        let mut merged = crate::team_federation::interleave(local_results, team_results);
        merged.truncate(SEARCH_LIMIT);
        send_result(&response_tx, &request, Ok(merged), true);
    }
}

fn clone_results(results: &[SearchResult]) -> Vec<SearchResult> {
    results
        .iter()
        .map(|result| SearchResult {
            session: result.session.clone(),
            snippet: result.snippet.clone(),
        })
        .collect()
}

fn run_request(
    store: &Store,
    engine: &SearchEngine,
    request: &SearchRequest,
) -> anyhow::Result<Vec<SearchResult>> {
    if request.query.trim().is_empty() {
        return recent_sessions(store, request);
    }
    engine.search(&request.query, &request.filters, SEARCH_LIMIT)
}

fn recent_sessions(store: &Store, request: &SearchRequest) -> anyhow::Result<Vec<SearchResult>> {
    let recent = store.list_recent_sessions_for_search_scope(
        request.filters.sources.as_deref(),
        request.filters.time_range,
        &request.filters.scope,
        None,
        SEARCH_LIMIT,
    )?;
    Ok(recent.into_iter().map(|session| SearchResult { session, snippet: None }).collect())
}

fn send_result(
    response_tx: &Sender<SearchResponse>,
    request: &SearchRequest,
    result: anyhow::Result<Vec<SearchResult>>,
    preserve_selection: bool,
) {
    let _ = response_tx.send(SearchResponse {
        id: request.id,
        query: request.query.clone(),
        result: result.map_err(|err| format!("Search error: {err}")),
        preserve_selection,
    });
}

fn send_error(response_tx: &Sender<SearchResponse>, request: SearchRequest, error: String) {
    let _ = response_tx.send(SearchResponse {
        id: request.id,
        query: request.query,
        result: Err(error),
        preserve_selection: false,
    });
}
