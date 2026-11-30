use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use crate::db::search::{SearchEngine, SearchFilters};
use crate::db::store::Store;
use crate::embedding::EmbeddingProvider;
use crate::types::{MatchSource, SearchResult};

const SEARCH_LIMIT: usize = 200;
const FETCH_MULTIPLIER: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchPhase {
    Text,
    Hybrid,
}

pub(crate) struct SearchRequest {
    pub(crate) id: u64,
    pub(crate) query: String,
    pub(crate) filters: SearchFilters,
    pub(crate) semantic_ready: bool,
}

pub(crate) struct SearchResponse {
    pub(crate) id: u64,
    pub(crate) query: String,
    pub(crate) phase: SearchPhase,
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
    crate::db::schema::register_sqlite_vec();

    let store = match Store::open() {
        Ok(store) => store,
        Err(err) => {
            while let Ok(request) = request_rx.recv() {
                send_error(
                    &response_tx,
                    request,
                    SearchPhase::Text,
                    format!("Search error: {err}"),
                );
            }
            return;
        }
    };

    let engine = SearchEngine::new(&store.conn);
    let mut provider = None;
    let mut embedding_error = None;

    while let Ok(mut request) = request_rx.recv() {
        while let Ok(next) = request_rx.try_recv() {
            request = next;
        }

        run_request(&store, &engine, &mut provider, &mut embedding_error, request, &response_tx);
    }
}

fn run_request(
    store: &Store,
    engine: &SearchEngine,
    provider: &mut Option<EmbeddingProvider>,
    embedding_error: &mut Option<String>,
    request: SearchRequest,
    response_tx: &Sender<SearchResponse>,
) {
    run_request_with_loader(store, engine, provider, embedding_error, request, response_tx, || {
        EmbeddingProvider::new(false)
    });
}

fn run_request_with_loader(
    store: &Store,
    engine: &SearchEngine,
    provider: &mut Option<EmbeddingProvider>,
    embedding_error: &mut Option<String>,
    request: SearchRequest,
    response_tx: &Sender<SearchResponse>,
    load_provider: impl FnOnce() -> anyhow::Result<EmbeddingProvider>,
) {
    if request.query.trim().is_empty() {
        send_result(response_tx, &request, SearchPhase::Text, recent_sessions(store, &request));
        return;
    }

    let text_result = engine.hybrid_search(
        &request.query,
        None,
        &request.filters,
        SEARCH_LIMIT,
        FETCH_MULTIPLIER,
    );
    let text_ok = text_result.is_ok();
    send_result(response_tx, &request, SearchPhase::Text, text_result);

    if !text_ok || !request.semantic_ready {
        return;
    }

    if let Some(error) = embedding_error.as_ref() {
        send_error(response_tx, request, SearchPhase::Hybrid, error.clone());
        return;
    }

    if provider.is_none() {
        match load_provider() {
            Ok(next_provider) => {
                *provider = Some(next_provider);
            }
            Err(err) => {
                let message = format!("Semantic unavailable - using text search only: {err}");
                *embedding_error = Some(message.clone());
                send_error(response_tx, request, SearchPhase::Hybrid, message);
                return;
            }
        }
    }

    let embedding = provider
        .as_ref()
        .and_then(|p| p.embed_query(&[request.query.as_str()]).ok())
        .and_then(|mut e| if e.is_empty() { None } else { Some(e.swap_remove(0)) });

    let Some(embedding) = embedding else {
        send_error(
            response_tx,
            request,
            SearchPhase::Hybrid,
            "Semantic unavailable - using text search only".to_string(),
        );
        return;
    };

    let hybrid_result = engine.hybrid_search(
        &request.query,
        Some(embedding.as_slice()),
        &request.filters,
        SEARCH_LIMIT,
        FETCH_MULTIPLIER,
    );
    send_result(response_tx, &request, SearchPhase::Hybrid, hybrid_result);
}

fn recent_sessions(store: &Store, request: &SearchRequest) -> anyhow::Result<Vec<SearchResult>> {
    let recent = store.list_recent_sessions_for_search_scope(
        request.filters.sources.as_deref(),
        request.filters.time_range,
        &request.filters.scope,
        None,
        SEARCH_LIMIT,
    )?;
    Ok(recent
        .into_iter()
        .map(|session| SearchResult { session, match_source: MatchSource::Fts, snippet: None })
        .collect())
}

fn send_result(
    response_tx: &Sender<SearchResponse>,
    request: &SearchRequest,
    phase: SearchPhase,
    result: anyhow::Result<Vec<SearchResult>>,
) {
    let _ = response_tx.send(SearchResponse {
        id: request.id,
        query: request.query.clone(),
        phase,
        result: result.map_err(|err| format!("Search error: {err}")),
    });
}

fn send_error(
    response_tx: &Sender<SearchResponse>,
    request: SearchRequest,
    phase: SearchPhase,
    error: String,
) {
    let _ = response_tx.send(SearchResponse {
        id: request.id,
        query: request.query,
        phase,
        result: Err(error),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::tui::app::App;

    #[test]
    fn dropped_hybrid_init_error_still_completes_next_search() {
        crate::db::schema::register_sqlite_vec();
        let store = Store::open_in_memory().unwrap();
        let engine = SearchEngine::new(&store.conn);
        let (response_tx, response_rx) = mpsc::channel();
        let mut provider = None;
        let mut embedding_error = None;

        let mut app = App::new(&store, Vec::new(), AppConfig::default());
        app.config.semantic_enabled = true;
        app.semantic_progress.done_sessions = 1;

        let filters = SearchFilters {
            sources: None,
            time_range: crate::db::search::TimeRange::All,
            scope: crate::project_scope::ProjectScope::Global,
            thread_role: None,
            excluded_session_id: None,
        };

        app.query = "first".to_string();
        app.active_search_id = 1;
        run_request_with_loader(
            &store,
            &engine,
            &mut provider,
            &mut embedding_error,
            SearchRequest {
                id: 1,
                query: "first".to_string(),
                filters: filters.clone(),
                semantic_ready: true,
            },
            &response_tx,
            || anyhow::bail!("offline model missing"),
        );

        app.query = "second".to_string();
        app.active_search_id = 2;
        while let Ok(resp) = response_rx.try_recv() {
            app.apply_search_response(&store, resp);
        }
        assert!(!app.embedding_unavailable);

        run_request_with_loader(
            &store,
            &engine,
            &mut provider,
            &mut embedding_error,
            SearchRequest { id: 2, query: "second".to_string(), filters, semantic_ready: true },
            &response_tx,
            || unreachable!("failed init must not retry"),
        );
        while let Ok(resp) = response_rx.try_recv() {
            app.apply_search_response(&store, resp);
        }

        assert_eq!(app.search_feedback, None);
        assert!(app.embedding_unavailable);
        assert!(
            app.status_message.as_deref().is_some_and(|msg| msg.contains("offline model missing")),
            "{:?}",
            app.status_message
        );
    }
}
