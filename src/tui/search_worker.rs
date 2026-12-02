use std::sync::mpsc::{self, Receiver, Sender};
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
}

pub(crate) struct SearchWorker {
    request_tx: Sender<SearchRequest>,
    response_rx: Receiver<SearchResponse>,
}

impl SearchWorker {
    pub(crate) fn spawn() -> Self {
        let (request_tx, request_rx) = mpsc::channel();
        let (response_tx, response_rx) = mpsc::channel();

        thread::spawn(move || run_worker(request_rx, response_tx));

        Self { request_tx, response_rx }
    }

    pub(crate) fn search(&self, request: SearchRequest) -> bool {
        self.request_tx.send(request).is_ok()
    }

    pub(crate) fn try_recv(&self) -> Option<SearchResponse> {
        self.response_rx.try_recv().ok()
    }
}

fn run_worker(request_rx: Receiver<SearchRequest>, response_tx: Sender<SearchResponse>) {
    let store = match Store::default_db_path().and_then(|path| Store::open_at(&path)) {
        Ok(store) => store,
        Err(err) => {
            while let Ok(request) = request_rx.recv() {
                send_error(&response_tx, request, format!("Search error: {err}"));
            }
            return;
        }
    };

    let engine = SearchEngine::new(&store.conn);

    while let Ok(mut request) = request_rx.recv() {
        while let Ok(next) = request_rx.try_recv() {
            request = next;
        }

        run_request(&store, &engine, request, &response_tx);
    }
}

fn run_request(
    store: &Store,
    engine: &SearchEngine,
    request: SearchRequest,
    response_tx: &Sender<SearchResponse>,
) {
    if request.query.trim().is_empty() {
        send_result(response_tx, &request, recent_sessions(store, &request));
        return;
    }

    let text_result = engine.search(&request.query, &request.filters, SEARCH_LIMIT);
    send_result(response_tx, &request, text_result);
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
) {
    let _ = response_tx.send(SearchResponse {
        id: request.id,
        query: request.query.clone(),
        result: result.map_err(|err| format!("Search error: {err}")),
    });
}

fn send_error(response_tx: &Sender<SearchResponse>, request: SearchRequest, error: String) {
    let _ = response_tx.send(SearchResponse {
        id: request.id,
        query: request.query,
        result: Err(error),
    });
}
