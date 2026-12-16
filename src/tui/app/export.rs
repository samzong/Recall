use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::{Result, bail};

use super::*;
use crate::export::{ExportIncludes, ExportOptions, write_jsonl_with_policy};
use crate::types::{Message, Session};

const MULTI_TEXT_SEPARATOR: &str =
    "\n================================================================================\n\n";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ExportOrigin {
    #[default]
    Viewing,
    SelectedSessions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportFormat {
    Markdown,
    Jsonl,
    Text,
}

impl ExportFormat {
    pub(crate) fn from_path(path: &str) -> Self {
        let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext.eq_ignore_ascii_case("jsonl") {
            Self::Jsonl
        } else if ext.eq_ignore_ascii_case("txt") {
            Self::Text
        } else {
            Self::Markdown
        }
    }
}

pub(crate) struct ExportResponse {
    request_id: u64,
    skipped_missing: usize,
    result: Result<String, String>,
}

#[derive(Default)]
pub(crate) struct ExportState {
    pub(crate) path: String,
    pub(crate) cursor: usize,
    pub(crate) origin: ExportOrigin,
    pub(crate) sessions: Vec<Session>,
    pub(super) skipped_missing: usize,
    request_id: u64,
    rx: Option<mpsc::Receiver<ExportResponse>>,
}

pub(crate) fn toggle_export_extension(path: &str) -> String {
    let trimmed = path.trim_end();
    if let Some(stem) = strip_ascii_suffix(trimmed, ".jsonl") {
        format!("{stem}.md")
    } else if let Some(stem) = strip_ascii_suffix(trimmed, ".md") {
        format!("{stem}.jsonl")
    } else if let Some(stem) = strip_ascii_suffix(trimmed, ".txt") {
        format!("{stem}.jsonl")
    } else if trimmed.is_empty() {
        ".jsonl".to_string()
    } else {
        format!("{trimmed}.jsonl")
    }
}

fn strip_ascii_suffix<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    if value.len() < suffix.len() {
        return None;
    }
    let split = value.len() - suffix.len();
    if !value.is_char_boundary(split) {
        return None;
    }
    value[split..].eq_ignore_ascii_case(suffix).then_some(&value[..split])
}

fn render_text_bundle(sessions: &[(Session, Vec<Message>)]) -> String {
    sessions
        .iter()
        .map(|(session, messages)| transcript::render_plain(session, messages))
        .collect::<Vec<_>>()
        .join(MULTI_TEXT_SEPARATOR)
}

fn load_export_pairs(
    store: &Store,
    sessions: &[Session],
    viewing_fallback: Option<(&str, &[Message])>,
) -> Result<Vec<(Session, Vec<Message>)>> {
    let mut pairs = Vec::with_capacity(sessions.len());
    for session in sessions {
        let is_viewing_fallback =
            viewing_fallback.is_some_and(|(viewed_id, _)| viewed_id == session.id);
        let is_team = crate::team_federation::is_team_session(session);
        if !is_team && !is_viewing_fallback && store.get_session_by_id(&session.id)?.is_none() {
            continue;
        }
        let mut messages = store.get_messages(&session.id)?;
        if messages.is_empty()
            && let Some((viewed_id, viewed_messages)) = viewing_fallback
            && viewed_id == session.id
        {
            messages = viewed_messages.to_vec();
        }
        pairs.push((session.clone(), messages));
    }
    if pairs.is_empty() {
        bail!("All selected sessions are already missing");
    }
    Ok(pairs)
}

fn write_from_store(
    store: &Store,
    sessions: &[Session],
    format: ExportFormat,
    path: &Path,
) -> Result<()> {
    match format {
        ExportFormat::Jsonl => {
            let options = ExportOptions {
                session_ids: sessions.iter().map(|s| s.id.clone()).collect(),
                sources: None,
                time_range: TimeRange::All,
                scope: ProjectScope::Global,
                thread_role: None,
                limit: None,
                includes: ExportIncludes::full(),
            };
            crate::session::write_file_atomically(path, |file| {
                write_jsonl_with_policy(store, &options, file, false, false)
            })
        }
        ExportFormat::Markdown => {
            let pairs = load_export_pairs(store, sessions, None)?;
            let content = transcript::render_markdown_bundle(&pairs);
            crate::session::write_file_atomically(path, |file| {
                Ok(file.write_all(content.as_bytes())?)
            })
        }
        ExportFormat::Text => {
            let pairs = load_export_pairs(store, sessions, None)?;
            let content = render_text_bundle(&pairs);
            crate::session::write_file_atomically(path, |file| {
                Ok(file.write_all(content.as_bytes())?)
            })
        }
    }
}

fn serialize_in_memory(
    store: &Store,
    sessions: &[Session],
    format: ExportFormat,
    viewing_fallback: Option<(&str, &[Message])>,
) -> Result<Vec<u8>> {
    match format {
        ExportFormat::Jsonl => {
            let options = ExportOptions {
                session_ids: sessions.iter().map(|s| s.id.clone()).collect(),
                sources: None,
                time_range: TimeRange::All,
                scope: ProjectScope::Global,
                thread_role: None,
                limit: None,
                includes: ExportIncludes::full(),
            };
            let mut buffer = Vec::new();
            write_jsonl_with_policy(store, &options, &mut buffer, false, false)?;
            Ok(buffer)
        }
        ExportFormat::Markdown => {
            let pairs = load_export_pairs(store, sessions, viewing_fallback)?;
            Ok(transcript::render_markdown_bundle(&pairs).into_bytes())
        }
        ExportFormat::Text => {
            let pairs = load_export_pairs(store, sessions, viewing_fallback)?;
            Ok(render_text_bundle(&pairs).into_bytes())
        }
    }
}

impl App {
    pub(super) fn start_export(&mut self) {
        let Some(session) = self.viewing.session.clone() else {
            return;
        };
        self.start_export_sessions(vec![session], ExportOrigin::Viewing);
    }

    pub(super) fn start_export_sessions(&mut self, sessions: Vec<Session>, origin: ExportOrigin) {
        if sessions.is_empty() {
            return;
        }
        if self.export.rx.is_some() {
            self.status_message = Some("Export already in progress".to_string());
            return;
        }
        let base_dir = std::env::current_dir().ok().or_else(dirs::home_dir);
        let default_name = if sessions.len() == 1 {
            let session = &sessions[0];
            let safe_title: String = session
                .title
                .chars()
                .take(40)
                .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                .collect();
            let safe_title = if safe_title.trim_matches('_').is_empty() {
                "session".to_string()
            } else {
                safe_title
            };
            let source = self.source_label_for(&session.source);
            format!("recall-{source}-{safe_title}.md")
        } else {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M");
            format!("recall-{}-sessions-{stamp}.md", sessions.len())
        };
        let default_path = match base_dir {
            Some(dir) => dir.join(&default_name),
            None => PathBuf::from(&default_name),
        };
        self.export.path = default_path.display().to_string();
        self.export.cursor = self.export.path.len();
        self.export.origin = origin;
        self.export.sessions = sessions;
        self.export.skipped_missing = 0;
        self.mode = AppMode::ExportInput;
    }

    pub(super) fn handle_export_key(&mut self, key: KeyEvent, store: &Store) {
        match key.code {
            KeyCode::Esc => {
                self.restore_mode_from_export_origin();
                self.export.path.clear();
                self.export.cursor = 0;
                self.export.sessions.clear();
                self.export.skipped_missing = 0;
            }
            KeyCode::Tab => {
                self.export.path = toggle_export_extension(&self.export.path);
                self.export.cursor = self.export.path.len();
            }
            KeyCode::Enter => {
                let path = std::mem::take(&mut self.export.path);
                let sessions = std::mem::take(&mut self.export.sessions);
                let origin = self.export.origin;
                let prior_missing = std::mem::take(&mut self.export.skipped_missing);
                self.export.cursor = 0;
                self.restore_mode_from_export_origin();
                self.spawn_export(path, sessions, origin, prior_missing, store);
            }
            KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Left | KeyCode::Right => {
                edit_text(&mut self.export.path, &mut self.export.cursor, key.code);
            }
            _ => {}
        }
    }

    fn restore_mode_from_export_origin(&mut self) {
        self.mode = match self.export.origin {
            ExportOrigin::Viewing => AppMode::Viewing,
            ExportOrigin::SelectedSessions if !self.selection.is_empty() => {
                AppMode::SelectedSessions
            }
            ExportOrigin::SelectedSessions => AppMode::Search,
        };
    }

    fn spawn_export(
        &mut self,
        path: String,
        sessions: Vec<Session>,
        origin: ExportOrigin,
        prior_missing: usize,
        store: &Store,
    ) {
        if sessions.is_empty() {
            return;
        }
        if self.export.rx.is_some() {
            self.status_message = Some("Export already in progress".to_string());
            return;
        }
        let path = path.trim().to_string();
        if path.is_empty() {
            self.status_message = Some("Export failed: empty path".to_string());
            return;
        }
        let format = ExportFormat::from_path(&path);
        let requested_count = sessions.len() + prior_missing;
        let mut present = Vec::with_capacity(sessions.len());
        let mut missing_ids = HashSet::new();
        for session in sessions {
            let is_team = crate::team_federation::is_team_session(&session);
            let is_viewing = origin == ExportOrigin::Viewing
                && self.viewing.session.as_ref().is_some_and(|v| v.id == session.id);
            if is_team || is_viewing {
                present.push(session);
                continue;
            }
            match store.get_session_by_id(&session.id) {
                Ok(Some(fresh)) => present.push(fresh),
                Ok(None) => {
                    missing_ids.insert(session.id);
                }
                Err(_) => present.push(session),
            }
        }
        let skipped_missing = prior_missing + missing_ids.len();
        if !missing_ids.is_empty() {
            self.prune_missing_results(&missing_ids, store);
            if origin == ExportOrigin::SelectedSessions && self.selection.is_empty() {
                self.mode = AppMode::Search;
            }
        }
        if present.is_empty() {
            self.status_message = Some(if requested_count <= 1 {
                "Selected session is already missing".to_string()
            } else {
                "All selected sessions are already missing".to_string()
            });
            return;
        }

        let has_team = present.iter().any(crate::team_federation::is_team_session);
        if has_team && format == ExportFormat::Jsonl {
            self.status_message =
                Some("Export failed: team remote sessions cannot be exported as JSONL".to_string());
            return;
        }

        self.export.request_id = self.export.request_id.wrapping_add(1);
        let request_id = self.export.request_id;
        let (tx, rx) = mpsc::channel();
        self.export.rx = Some(rx);
        self.status_message = Some(format!("Exporting to {path}..."));

        let db_path = store.conn.path().filter(|p| !p.is_empty()).map(PathBuf::from);
        if let Some(db_path) = db_path
            && !has_team
        {
            std::thread::spawn(move || {
                let result = Store::open_read_only_at(&db_path)
                    .and_then(|ro_store| {
                        write_from_store(&ro_store, &present, format, Path::new(&path))
                    })
                    .map(|()| path)
                    .map_err(|error| error.to_string());
                let _ = tx.send(ExportResponse { request_id, skipped_missing, result });
            });
            return;
        }

        let viewing_fallback = if origin == ExportOrigin::Viewing {
            self.viewing
                .session
                .as_ref()
                .map(|session| (session.id.as_str(), self.viewing.messages.as_slice()))
        } else {
            None
        };
        let payload = serialize_in_memory(store, &present, format, viewing_fallback);
        std::thread::spawn(move || {
            let result = payload
                .and_then(|bytes| {
                    crate::session::write_file_atomically(Path::new(&path), |file| {
                        Ok(file.write_all(&bytes)?)
                    })
                })
                .map(|()| path)
                .map_err(|error| error.to_string());
            let _ = tx.send(ExportResponse { request_id, skipped_missing, result });
        });
    }

    pub(crate) fn poll_export(&mut self) {
        let Some(rx) = self.export.rx.as_ref() else {
            return;
        };
        let response = match rx.try_recv() {
            Ok(response) => response,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.export.rx = None;
                self.status_message = Some("Export failed: worker stopped".to_string());
                return;
            }
        };
        self.export.rx = None;
        if response.request_id != self.export.request_id {
            return;
        }
        self.status_message = Some(match response.result {
            Ok(path) if response.skipped_missing > 0 => {
                format!("Exported to {path} ({} already missing)", response.skipped_missing)
            }
            Ok(path) => format!("Exported to {path}"),
            Err(error) => format!("Export failed: {error}"),
        });
    }
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
