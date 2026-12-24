use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::db::store::Store;
use crate::tui::viewing_state::{
    SanitizedLine, ViewingLineage, ViewingParent, ViewingSessionSummary, build_viewing_caches,
};
use crate::types::{Message, Session, SessionEventRecord, SessionUsageEventRecord};

pub(crate) struct ViewingRequest {
    pub(crate) id: u64,
    pub(crate) session: Session,
}

pub(crate) struct ViewingData {
    pub(crate) session: Session,
    pub(crate) messages: Vec<Message>,
    pub(crate) events: Vec<SessionEventRecord>,
    pub(crate) usage_events: Vec<SessionUsageEventRecord>,
    pub(crate) summary: ViewingSessionSummary,
    pub(crate) lineage: ViewingLineage,
    pub(crate) children: Vec<Session>,
    pub(crate) lines: Vec<Vec<SanitizedLine>>,
}

impl ViewingData {
    fn load_team(session: Session) -> Self {
        let (session, messages) =
            if let Some((hit, _)) = crate::team_federation::get_session(&session.id) {
                (hit.to_session(), hit.to_messages())
            } else {
                let messages = session
                    .summary
                    .iter()
                    .map(|summary| Message {
                        session_id: session.id.clone(),
                        role: crate::types::Role::Assistant,
                        content: summary.clone(),
                        timestamp: Some(session.started_at),
                        seq: 0,
                        ..Default::default()
                    })
                    .collect();
                (session, messages)
            };
        let summary = ViewingSessionSummary::from_session(&messages, session.duration_minutes, 0);
        let lines = build_viewing_caches(&messages);
        Self {
            session,
            messages,
            events: Vec::new(),
            usage_events: Vec::new(),
            summary,
            lineage: ViewingLineage { role: None, parents: Vec::new() },
            children: Vec::new(),
            lines,
        }
    }

    pub(crate) fn load(store: &Store, session: Session) -> anyhow::Result<Self> {
        if session.locations.iter().any(|location| location.host.id == "team")
            && store.get_session_by_id(&session.id)?.is_none()
        {
            return Ok(Self::load_team(session));
        }
        let tx = store.conn.unchecked_transaction()?;
        let session = store.get_session_by_id(&session.id)?.unwrap_or(session);
        let messages = store.get_messages(&session.id)?;
        let usage_events = store.list_usage_events_for_session(&session.id)?;
        let events = store.list_session_events_for_session(&session.id)?;
        let topology = store.session_topology(&session.id)?;
        let parents = topology
            .parents
            .iter()
            .map(|parent| {
                Ok(ViewingParent {
                    relation: parent.relation,
                    source: parent.source.clone(),
                    source_id: parent.source_id.clone(),
                    indexed: store.resolve_parent(&session.id, parent)?.is_some(),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let children = store.child_subagents(&session.id)?;
        tx.commit()?;
        let summary = ViewingSessionSummary::from_session(
            &messages,
            session.duration_minutes,
            usage_events.len(),
        );
        let lines = build_viewing_caches(&messages);
        Ok(Self {
            session,
            messages,
            events,
            usage_events,
            summary,
            lineage: ViewingLineage { role: topology.thread_role, parents },
            children,
            lines,
        })
    }
}

pub(crate) struct ViewingResponse {
    pub(crate) id: u64,
    pub(crate) session_id: String,
    pub(crate) result: Result<ViewingData, String>,
}

pub(crate) struct ViewingWorker {
    request_tx: Sender<ViewingRequest>,
    team_tx: Option<Sender<ViewingRequest>>,
    response_rx: Receiver<ViewingResponse>,
}

impl ViewingWorker {
    pub(crate) fn spawn(path: PathBuf) -> Self {
        let (response_tx, response_rx) = mpsc::channel();
        let team_tx = crate::team_federation::is_installed()
            .then(|| Self::spawn_reader(path.clone(), response_tx.clone()));
        let request_tx = Self::spawn_reader(path, response_tx);
        Self { request_tx, team_tx, response_rx }
    }

    fn spawn_reader(path: PathBuf, response_tx: Sender<ViewingResponse>) -> Sender<ViewingRequest> {
        let (request_tx, request_rx) = mpsc::channel::<ViewingRequest>();
        std::thread::spawn(move || {
            let store = Store::open_read_only_at(&path);
            while let Ok(mut request) = request_rx.recv() {
                while let Ok(next) = request_rx.try_recv() {
                    request = next;
                }
                let result = match &store {
                    Ok(store) => ViewingData::load(store, request.session.clone())
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                if response_tx
                    .send(ViewingResponse {
                        id: request.id,
                        session_id: request.session.id,
                        result,
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        request_tx
    }

    pub(crate) fn refresh(&self, request: ViewingRequest) -> bool {
        if crate::team_federation::is_team_session(&request.session)
            && let Some(tx) = &self.team_tx
        {
            return tx.send(request).is_ok();
        }
        self.request_tx.send(request).is_ok()
    }

    pub(crate) fn try_recv(&self) -> Result<ViewingResponse, mpsc::TryRecvError> {
        self.response_rx.try_recv()
    }
}

#[cfg(test)]
mod tests;
