use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use crate::db::store::{IndexedSessionMeta, ParserStateMeta, SessionPath};

use super::RawSession;

pub(crate) type SessionSink<'a> = dyn FnMut(RawSession) -> anyhow::Result<()> + 'a;

pub(crate) struct AdapterSyncContext<'a> {
    source: String,
    target_source_id: Option<String>,
    session_meta: HashMap<String, IndexedSessionMeta>,
    session_paths: HashMap<String, SessionPath>,
    imported_ids: HashSet<String>,
    usage_state: HashMap<String, ParserStateMeta>,
    event_state: HashMap<String, ParserStateMeta>,
    metadata_state: HashMap<String, ParserStateMeta>,
    usage_only: bool,
    force: Cell<bool>,
    pub(crate) changed_paths: HashSet<std::path::PathBuf>,
    pub(crate) changed_ids: HashSet<String>,
    pub(crate) refresh_global: bool,
    #[cfg(unix)]
    pub(crate) target_files: Option<std::rc::Rc<super::scan_cache::TargetFiles>>,
    pub(crate) rollout_cache: Option<std::rc::Rc<super::codex::RolloutCache>>,
    scan_plan: Option<std::sync::Arc<super::scan_cache::ScanPlan>>,
    session_sink: Option<RefCell<&'a mut super::SessionSink<'a>>>,
}

#[derive(Default)]
pub(crate) struct AdapterSyncContextParts {
    pub(crate) session_meta: HashMap<String, IndexedSessionMeta>,
    pub(crate) session_paths: HashMap<String, SessionPath>,
    pub(crate) imported_ids: HashSet<String>,
    pub(crate) usage_state: HashMap<String, ParserStateMeta>,
    pub(crate) event_state: HashMap<String, ParserStateMeta>,
    pub(crate) metadata_state: HashMap<String, ParserStateMeta>,
}

impl<'a> AdapterSyncContext<'a> {
    pub(crate) fn new(
        source: String,
        session_meta: HashMap<String, IndexedSessionMeta>,
        session_paths: HashMap<String, SessionPath>,
        imported_ids: HashSet<String>,
        usage_state: HashMap<String, ParserStateMeta>,
        event_state: HashMap<String, ParserStateMeta>,
        mut metadata_state: HashMap<String, ParserStateMeta>,
    ) -> Self {
        for (id, state) in &mut metadata_state {
            if let Some(events) = event_state.get(id) {
                state.source_updated_at = events.source_updated_at;
            }
        }
        Self {
            source,
            target_source_id: None,
            session_meta,
            session_paths,
            imported_ids,
            usage_state,
            event_state,
            metadata_state,
            usage_only: false,
            force: Cell::new(false),
            changed_paths: HashSet::new(),
            changed_ids: HashSet::new(),
            refresh_global: false,
            #[cfg(unix)]
            target_files: None,
            rollout_cache: None,
            scan_plan: None,
            session_sink: None,
        }
    }

    pub(crate) fn with_scan_plan(
        mut self,
        plan: std::sync::Arc<super::scan_cache::ScanPlan>,
    ) -> Self {
        self.scan_plan = Some(plan);
        self
    }

    pub(crate) fn scan_plan(&self) -> Option<&super::scan_cache::ScanPlan> {
        self.scan_plan.as_deref()
    }

    pub(crate) fn with_usage_only(mut self, usage_only: bool) -> Self {
        self.usage_only = usage_only;
        self
    }

    pub(crate) fn is_usage_only(&self) -> bool {
        self.usage_only
    }

    pub(crate) fn with_force(self, force: bool) -> Self {
        self.force.set(force);
        self
    }

    pub(crate) fn is_force(&self) -> bool {
        self.force.get()
    }

    pub(crate) fn scoped_force<R>(&self, force: bool, f: impl FnOnce() -> R) -> R {
        struct Reset<'a>(&'a Cell<bool>, bool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let previous = self.force.replace(self.force.get() || force);
        let _reset = Reset(&self.force, previous);
        f()
    }

    pub(crate) fn with_session_sink(mut self, sink: &'a mut SessionSink<'a>) -> Self {
        self.session_sink = Some(RefCell::new(sink));
        self
    }

    pub(crate) fn stream_session(&self, raw: RawSession) -> anyhow::Result<Option<RawSession>> {
        match &self.session_sink {
            Some(sink) => (sink.borrow_mut())(raw).map(|()| None),
            None => Ok(Some(raw)),
        }
    }

    pub(crate) fn restricted_to(mut self, target_source_id: &str) -> Self {
        self.session_meta.retain(|id, _| id == target_source_id);
        self.session_paths.retain(|id, _| id == target_source_id);
        self.imported_ids.retain(|id| id == target_source_id);
        self.usage_state.retain(|id, _| id == target_source_id);
        self.event_state.retain(|id, _| id == target_source_id);
        self.metadata_state.retain(|id, _| id == target_source_id);
        self.target_source_id = Some(target_source_id.to_string());
        self
    }

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn target_source_id(&self) -> Option<&str> {
        self.target_source_id.as_deref()
    }

    pub(crate) fn imported_source_ids(&self) -> &HashSet<String> {
        &self.imported_ids
    }

    pub(crate) fn session_meta(&self) -> &HashMap<String, IndexedSessionMeta> {
        &self.session_meta
    }

    pub(crate) fn session_path(&self, source_id: &str) -> Option<&SessionPath> {
        self.session_paths.get(source_id)
    }

    pub(crate) fn session_paths(&self) -> impl Iterator<Item = &SessionPath> {
        self.session_paths.values()
    }

    pub(crate) fn has_existing_sessions(&self) -> bool {
        !self.session_meta.is_empty()
    }

    pub(crate) fn usage_state(&self) -> &HashMap<String, ParserStateMeta> {
        &self.usage_state
    }

    pub(crate) fn event_state(&self) -> &HashMap<String, ParserStateMeta> {
        &self.event_state
    }

    pub(crate) fn metadata_state(&self) -> &HashMap<String, ParserStateMeta> {
        &self.metadata_state
    }

    pub(crate) fn into_parts(self) -> AdapterSyncContextParts {
        AdapterSyncContextParts {
            session_meta: self.session_meta,
            session_paths: self.session_paths,
            imported_ids: self.imported_ids,
            usage_state: self.usage_state,
            event_state: self.event_state,
            metadata_state: self.metadata_state,
        }
    }

    pub(crate) fn clone_parts(&self) -> AdapterSyncContextParts {
        AdapterSyncContextParts {
            session_meta: self.session_meta.clone(),
            session_paths: self.session_paths.clone(),
            imported_ids: self.imported_ids.clone(),
            usage_state: self.usage_state.clone(),
            event_state: self.event_state.clone(),
            metadata_state: self.metadata_state.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn empty_for_test(source: &str) -> Self {
        Self::new(
            source.to_string(),
            HashMap::new(),
            HashMap::new(),
            HashSet::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
        )
    }

    #[cfg(test)]
    pub(crate) fn from_store_for_test(
        store: &crate::db::store::Store,
        source: &str,
    ) -> anyhow::Result<Self> {
        Ok(Self::new(
            source.to_string(),
            store.session_meta_map(source)?,
            store
                .session_paths_for_source(source)?
                .into_iter()
                .map(|path| (path.source_id.clone(), path))
                .collect(),
            store.imported_source_ids(source)?,
            store.usage_state_meta_map(source)?,
            store.event_state_meta_map(source)?,
            store.metadata_state_meta_map(source)?,
        ))
    }
}
