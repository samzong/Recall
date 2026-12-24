use super::super::{ExportTransform, Shaper};
use crate::atif::{FieldModification, ModifiedFieldsMap, RedactionInfo, TruncationInfo};
use crate::types::SessionEventRecord;

pub(super) struct ShapedTracker {
    transform: ExportTransform,
    full_shaper: Shaper,
    policy_shaper: Shaper,
    strip_shaper: Shaper,
    redact_shaper: Shaper,
}

impl ShapedTracker {
    pub(super) fn new(transform: ExportTransform, directory: Option<&str>) -> Self {
        let policy_transform = ExportTransform {
            filter_event_files_to_project: transform.filter_event_files_to_project,
            strip_host_paths: transform.strip_host_paths,
            ..Default::default()
        };
        let strip_transform =
            ExportTransform { strip_host_paths: transform.strip_host_paths, ..Default::default() };
        let redact_transform =
            ExportTransform { redact_secrets: transform.redact_secrets, ..Default::default() };
        Self {
            transform,
            full_shaper: Shaper::new(transform, directory),
            policy_shaper: Shaper::new(policy_transform, directory),
            strip_shaper: Shaper::new(strip_transform, directory),
            redact_shaper: Shaper::new(redact_transform, directory),
        }
    }

    pub(super) fn transform(&self) -> ExportTransform {
        self.transform
    }

    pub(super) fn metadata_directory(
        &self,
        directory: Option<String>,
        repo_name: Option<&str>,
        mods: &mut ModifiedFieldsMap,
        key: &str,
    ) -> Option<String> {
        let raw = directory.clone();
        let mut shaped = self.full_shaper.metadata_directory(directory, repo_name);
        let mut redactions = Vec::new();
        if self.transform.strip_host_paths && shaped != raw {
            redactions.push(redaction_info("masked", "policy", "strip_host_paths"));
        }
        if self.transform.redact_secrets {
            let before_redact = shaped.clone();
            self.redact_shaper.opt_text(&mut shaped);
            if shaped != before_redact {
                redactions.push(redaction_info("masked", "secret", "redact_secrets"));
            }
        }
        record_redactions(mods, key, redactions);
        shaped
    }

    pub(super) fn shape_string(
        &self,
        raw: &str,
        mods: &mut ModifiedFieldsMap,
        key: &str,
    ) -> String {
        if !self.transform.strip_host_paths && !self.transform.redact_secrets {
            return raw.to_owned();
        }
        let mut current = raw.to_owned();
        let mut redactions = Vec::new();
        if self.transform.strip_host_paths {
            let before = current.clone();
            self.strip_shaper.text(&mut current);
            if current != before {
                redactions.push(redaction_info("masked", "policy", "strip_host_paths"));
            }
        }
        if self.transform.redact_secrets {
            let before = current.clone();
            self.redact_shaper.text(&mut current);
            if current != before {
                redactions.push(redaction_info("masked", "secret", "redact_secrets"));
            }
        }
        record_redactions(mods, key, redactions);
        current
    }

    pub(super) fn shape_opt_string(
        &self,
        raw: Option<&str>,
        mods: &mut ModifiedFieldsMap,
        key: &str,
    ) -> Option<String> {
        raw.map(|text| self.shape_string(text, mods, key))
    }

    pub(super) fn shape_source_file_path(
        &self,
        raw: Option<&str>,
        mods: &mut ModifiedFieldsMap,
        key: &str,
    ) -> Option<String> {
        let value = raw?;
        if self.transform.strip_host_paths {
            record_redactions(
                mods,
                key,
                vec![redaction_info("omitted", "policy", "strip_host_paths")],
            );
            return None;
        }
        Some(self.shape_string(value, mods, key))
    }

    pub(super) fn shape_event(
        &self,
        raw: &SessionEventRecord,
        action_mods: &mut ModifiedFieldsMap,
        summary_is_output: bool,
    ) -> SessionEventRecord {
        if !self.transform.shapes_records() {
            return raw.clone();
        }
        let mut after_policy = raw.clone();
        if self.transform.strip_host_paths || self.transform.filter_event_files_to_project {
            self.policy_shaper.event(&mut after_policy);
            self.policy_shaper.opt_text(&mut after_policy.error_message);
        }
        let mut shaped = after_policy.clone();
        if self.transform.redact_secrets {
            self.redact_shaper.event(&mut shaped);
            self.redact_shaper.opt_text(&mut shaped.name);
            self.redact_shaper.opt_text(&mut shaped.status);
            self.redact_shaper.opt_text(&mut shaped.error_message);
        }
        let mut track_change =
            |field: &str, policy_changed: bool, redact_changed: bool, omitted: bool| {
                let mut redactions = Vec::new();
                if policy_changed {
                    let strategy = if omitted { "omitted" } else { "masked" };
                    let code = if self.transform.strip_host_paths {
                        "strip_host_paths"
                    } else {
                        "filter_event_files_to_project"
                    };
                    redactions.push(redaction_info(strategy, "policy", code));
                }
                if redact_changed {
                    redactions.push(redaction_info("masked", "secret", "redact_secrets"));
                }
                record_redactions(action_mods, field, redactions);
            };
        track_change(
            "name",
            after_policy.name != raw.name,
            shaped.name != after_policy.name,
            false,
        );
        track_change(
            "arguments",
            after_policy.attrs_json != raw.attrs_json,
            shaped.attrs_json != after_policy.attrs_json,
            false,
        );
        if summary_is_output {
            track_change(
                "output",
                after_policy.summary != raw.summary,
                shaped.summary != after_policy.summary,
                false,
            );
        }
        track_change(
            "error",
            after_policy.error_message != raw.error_message,
            shaped.error_message != after_policy.error_message,
            false,
        );
        let ext_policy_changed = after_policy.status != raw.status
            || after_policy.target != raw.target
            || after_policy.files != raw.files;
        let ext_redact_changed = shaped.status != after_policy.status
            || shaped.target != after_policy.target
            || shaped.files != after_policy.files;
        let ext_omitted = (raw.target.is_some() && after_policy.target.is_none())
            || after_policy.files.len() < raw.files.len();
        track_change("extensions", ext_policy_changed, ext_redact_changed, ext_omitted);
        shaped
    }

    pub(super) fn shape_folded_result(
        &self,
        raw: &SessionEventRecord,
        action_mods: &mut ModifiedFieldsMap,
    ) -> SessionEventRecord {
        if !self.transform.shapes_records() {
            return raw.clone();
        }
        let mut after_policy = raw.clone();
        if self.transform.strip_host_paths || self.transform.filter_event_files_to_project {
            self.policy_shaper.event(&mut after_policy);
            self.policy_shaper.opt_text(&mut after_policy.error_message);
        }
        let mut shaped = after_policy.clone();
        if self.transform.redact_secrets {
            self.redact_shaper.event(&mut shaped);
            self.redact_shaper.opt_text(&mut shaped.error_message);
        }
        let mut redactions = Vec::new();
        if after_policy.summary != raw.summary {
            let code = if self.transform.strip_host_paths {
                "strip_host_paths"
            } else {
                "filter_event_files_to_project"
            };
            redactions.push(redaction_info("masked", "policy", code));
        }
        if shaped.summary != after_policy.summary {
            redactions.push(redaction_info("masked", "secret", "redact_secrets"));
        }
        record_redactions(action_mods, "output", redactions);
        let mut err_redactions = Vec::new();
        if after_policy.error_message != raw.error_message {
            let code = if self.transform.strip_host_paths {
                "strip_host_paths"
            } else {
                "filter_event_files_to_project"
            };
            err_redactions.push(redaction_info("masked", "policy", code));
        }
        if shaped.error_message != after_policy.error_message {
            err_redactions.push(redaction_info("masked", "secret", "redact_secrets"));
        }
        record_redactions(action_mods, "error", err_redactions);
        shaped
    }
}

pub(super) fn record_truncation(
    mods: &mut ModifiedFieldsMap,
    key: &str,
    original_bytes: Option<u64>,
) {
    let entry = mods.entry(key.to_owned()).or_insert_with(|| FieldModification {
        truncation: None,
        redactions: Vec::new(),
        extensions: None,
    });
    let merged_bytes = match (
        entry.truncation.as_ref().and_then(|existing| existing.original_bytes),
        original_bytes,
    ) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    entry.truncation = Some(TruncationInfo {
        original_bytes: merged_bytes,
        strategy: None,
        blob: None,
        extensions: None,
    });
}

fn redaction_info(strategy: &str, reason: &str, code: &str) -> RedactionInfo {
    RedactionInfo {
        strategy: Some(strategy.to_owned()),
        reason: Some(reason.to_owned()),
        code: Some(code.to_owned()),
        count: Some(1),
        extensions: None,
    }
}

fn record_redactions(mods: &mut ModifiedFieldsMap, key: &str, redactions: Vec<RedactionInfo>) {
    if redactions.is_empty() {
        return;
    }
    let entry = mods.entry(key.to_owned()).or_insert_with(|| FieldModification {
        truncation: None,
        redactions: Vec::new(),
        extensions: None,
    });
    for incoming in redactions {
        if let Some(existing) = entry.redactions.iter_mut().find(|item| {
            item.strategy == incoming.strategy
                && item.reason == incoming.reason
                && item.code == incoming.code
        }) {
            existing.count = Some(existing.count.unwrap_or(1).saturating_add(1));
        } else {
            entry.redactions.push(incoming);
        }
    }
}
