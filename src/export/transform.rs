use std::path::Path;

use crate::types::{FileEvidence, SessionEventRecord, SessionUsageEventRecord};

#[derive(Clone, Copy, Default)]
pub(crate) struct ExportTransform {
    pub(crate) change_page: bool,
    pub(crate) events_hot: bool,
    pub(crate) event_files: bool,
    pub(crate) skills: bool,
    pub(crate) message_previews: bool,
    pub(crate) filter_event_files_to_project: bool,
    pub(crate) redact_secrets: bool,
    pub(crate) strip_host_paths: bool,
    pub(crate) since_cursor: Option<i64>,
}

impl ExportTransform {
    pub(crate) fn shapes_records(&self) -> bool {
        self.filter_event_files_to_project || self.redact_secrets || self.strip_host_paths
    }
}

pub(crate) struct Shaper {
    transform: ExportTransform,
    directory: Option<String>,
    home: Option<String>,
}

impl Shaper {
    pub(crate) fn new(transform: ExportTransform, directory: Option<&str>) -> Self {
        let home = dirs::home_dir()
            .map(|path| path.to_string_lossy().trim_end_matches('/').to_string())
            .filter(|home| home.len() > 1);
        Self { transform, directory: directory.map(str::to_string), home }
    }

    fn inside_project(&self, path: &str) -> bool {
        self.directory.as_deref().is_some_and(|directory| Path::new(path).starts_with(directory))
    }

    fn host_path(path: &str) -> bool {
        path.starts_with(['/', '\\', '~'])
            || path.as_bytes().get(1) == Some(&b':')
            || path.split(['/', '\\']).any(|part| part == "..")
    }

    fn path_in_project(&self, path: &str) -> bool {
        if self.transform.change_page && Self::host_path(path) {
            return Path::new(path).is_absolute()
                && self.inside_project(path)
                && !path.split(['/', '\\']).any(|part| part == "..");
        }
        !Path::new(path).components().any(|part| matches!(part, std::path::Component::ParentDir))
            && (!crate::utils::recorded_absolute(path) || self.inside_project(path))
    }

    fn strip_path(&self, path: &str) -> String {
        if self.transform.change_page && Self::host_path(path) && !self.path_in_project(path) {
            return path.rsplit(['/', '\\', ':']).next().unwrap_or_default().to_owned();
        }
        let has_parent = Path::new(path)
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir));
        if !has_parent
            && let Some(directory) = self.directory.as_deref()
            && let Ok(relative) = Path::new(path).strip_prefix(directory)
        {
            let relative = relative.to_string_lossy();
            return if relative.is_empty() { ".".to_string() } else { relative.into_owned() };
        }
        if crate::utils::recorded_absolute(path) || has_parent {
            return Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        path.to_string()
    }

    pub(crate) fn text(&self, text: &mut String) {
        if self.transform.strip_host_paths {
            if let Some(directory) = self.directory.as_deref()
                && directory.len() >= 4
            {
                *text = text.replace(directory, ".");
            }
            if let Some(home) = self.home.as_deref() {
                *text = text.replace(home, "~");
            }
        }
        if self.transform.redact_secrets {
            *text = crate::share::secrets::redact_text(text);
        }
    }

    pub(crate) fn opt_text(&self, text: &mut Option<String>) {
        if let Some(text) = text.as_mut() {
            self.text(text);
        }
    }

    pub(crate) fn metadata_directory(
        &self,
        directory: Option<String>,
        repo_name: Option<&str>,
    ) -> Option<String> {
        if !self.transform.strip_host_paths {
            return directory;
        }
        if self.transform.change_page {
            return repo_name.or(directory.as_deref()).and_then(|path| {
                path.rsplit(['/', '\\', ':'])
                    .find(|part| !part.is_empty() && *part != "." && *part != "..")
                    .map(str::to_owned)
            });
        }
        repo_name.map(str::to_string).or_else(|| {
            directory
                .as_deref()
                .and_then(|path| Path::new(path).file_name())
                .map(|name| name.to_string_lossy().into_owned())
        })
    }

    pub(crate) fn event(&self, event: &mut SessionEventRecord) {
        let change = self.transform.change_page;
        let file_event = event.kind.starts_with("file_")
            || (change && event.target.as_deref().is_some_and(Self::host_path));
        if self.transform.filter_event_files_to_project {
            if event.target.as_deref().is_some_and(|target| {
                (file_event && !self.path_in_project(target))
                    || ((change || file_event)
                        && event
                            .files
                            .iter()
                            .any(|file| file.path == target && !self.file_in_project(file)))
            }) {
                event.target = None;
            }
            event.files.retain(|file| self.file_in_project(file));
        }
        if self.transform.strip_host_paths {
            event.source_path = None;
            if file_event
                && let Some(target) = event.target.as_mut()
                && (change || crate::utils::recorded_absolute(target))
            {
                *target = self.strip_path(target);
            }
            for file in &mut event.files {
                file.path = self.strip_path(&file.path);
                file.cwd = file.cwd.take().map(|cwd| self.strip_path(&cwd));
                if let Some(target) = file.target.as_mut() {
                    target.absolute_path = self.strip_path(&target.absolute_path);
                    target.repo_root = None;
                    if change {
                        target.repo_relative_path =
                            target.repo_relative_path.take().map(|p| self.strip_path(&p));
                    }
                }
            }
        }
        if self.transform.redact_secrets && !change {
            for file in &mut event.files {
                self.text(&mut file.path);
                self.opt_text(&mut file.cwd);
                if let Some(target) = file.target.as_mut() {
                    self.text(&mut target.absolute_path);
                    self.opt_text(&mut target.repo_root);
                    self.opt_text(&mut target.repo_relative_path);
                    self.opt_text(&mut target.repo_remote);
                }
            }
        }
        self.opt_text(&mut event.target);
        self.opt_text(&mut event.summary);
        self.opt_text(&mut event.attrs_json);
    }

    pub(super) fn event_file_path(
        &self,
        mut path: String,
        target: Option<&str>,
        cwd: Option<&str>,
    ) -> Option<String> {
        if self.transform.filter_event_files_to_project
            && !self.paths_in_project(&path, target, cwd)
        {
            return None;
        }
        if self.transform.strip_host_paths {
            path = self.strip_path(&path);
        }
        self.text(&mut path);
        Some(path)
    }

    fn file_in_project(&self, file: &FileEvidence) -> bool {
        self.paths_in_project(
            &file.path,
            file.target.as_ref().map(|t| t.absolute_path.as_str()),
            file.cwd.as_deref(),
        )
    }

    fn paths_in_project(&self, path: &str, target: Option<&str>, cwd: Option<&str>) -> bool {
        [Some(path), target, cwd].into_iter().flatten().all(|p| self.path_in_project(p))
    }

    pub(crate) fn usage(&self, usage: &mut SessionUsageEventRecord) {
        if self.transform.strip_host_paths {
            usage.source_path = None;
        }
        self.opt_text(&mut usage.raw_usage_json);
    }
}

pub(crate) fn parse_since_cursor(value: &str) -> Result<i64, String> {
    let cursor = value.parse::<i64>().map_err(|error| error.to_string())?;
    if cursor < 0 {
        return Err("cursor must not be negative".to_string());
    }
    Ok(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{FileEvidenceKind, FileOperation};

    fn shaper(strip: bool, filter: bool, redact: bool) -> Shaper {
        Shaper::new(
            ExportTransform {
                strip_host_paths: strip,
                filter_event_files_to_project: filter,
                redact_secrets: redact,
                ..Default::default()
            },
            Some("/work/acme/api"),
        )
    }

    fn file(path: &str) -> FileEvidence {
        FileEvidence {
            path: path.into(),
            operation: FileOperation::Read,
            kind: FileEvidenceKind::Call,
            cwd: None,
            target: None,
        }
    }

    #[test]
    fn filter_drops_files_outside_the_project() {
        let shaper = shaper(false, true, false);
        let mut event = SessionEventRecord {
            kind: "file_read".into(),
            actor: "assistant".into(),
            target: Some("/etc/passwd".into()),
            files: vec![
                file("/work/acme/api/src/lib.rs"),
                file("/work/acme/api/../../etc/passwd"),
                file("/etc/passwd"),
                file("src/a.rs"),
            ],
            ..Default::default()
        };
        shaper.event(&mut event);
        assert_eq!(event.files.len(), 2);
        assert_eq!(event.target, None);
    }

    #[test]
    fn strip_does_not_emit_parent_traversal_for_escaped_absolute_path() {
        let shaper = shaper(true, false, false);
        assert_eq!(shaper.strip_path("/work/acme/api/../../etc/passwd"), "passwd");
    }

    #[test]
    fn strip_makes_project_paths_relative_and_hides_others() {
        let shaper = shaper(true, false, false);
        let mut event = SessionEventRecord {
            kind: "file_write".into(),
            actor: "assistant".into(),
            target: Some("/work/acme/api/src/lib.rs".into()),
            source_path: Some("/Users/x/.codex/session.jsonl".into()),
            summary: Some("edited /work/acme/api/src/lib.rs".into()),
            files: vec![file("/work/acme/api/src/lib.rs"), file("/etc/hosts")],
            ..Default::default()
        };
        shaper.event(&mut event);
        assert_eq!(event.target.as_deref(), Some("src/lib.rs"));
        assert_eq!(event.source_path, None);
        assert_eq!(event.summary.as_deref(), Some("edited ./src/lib.rs"));
        assert_eq!(event.files[0].path, "src/lib.rs");
        assert_eq!(event.files[1].path, "hosts");
    }

    #[test]
    fn redaction_masks_credentials() {
        let shaper = shaper(false, false, true);
        let mut text =
            "key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEF done".to_string();
        shaper.text(&mut text);
        assert!(!text.contains("abcdefghijklmnopqrstuvwxyz0123456789"), "{text}");
    }

    #[test]
    fn cursor_parser_rejects_negative_and_garbage() {
        assert_eq!(parse_since_cursor("0"), Ok(0));
        assert_eq!(parse_since_cursor("42"), Ok(42));
        assert!(parse_since_cursor("-1").is_err());
        assert!(parse_since_cursor("x").is_err());
    }
}
