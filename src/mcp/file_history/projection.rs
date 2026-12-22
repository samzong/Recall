use super::*;

pub(in crate::mcp) const COVERAGE_COLUMNS: [&str; 7] = [
    "source",
    "registered",
    "supports_event_backfill",
    "indexed_sessions",
    "imported_sessions",
    "sessions_without_parser_state",
    "observed_parser_versions",
];

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(in crate::mcp) struct McpFileTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) absolute_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) repo_root: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) repo_relative_path: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) repo_remote: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(in crate::mcp) struct McpFileEvidence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) path: Option<String>,
    pub(super) operation: crate::types::FileOperation,
    pub(super) kind: crate::types::FileEvidenceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) cwd: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<McpFileTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(in crate::mcp) struct McpFileHistoryMatch {
    pub(super) evidence: McpFileEvidence,
    pub(super) match_basis: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(in crate::mcp) struct McpFileHistoryEvidence {
    pub(super) event_ref: String,
    pub(super) actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) message_seq: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) source_event_id: Option<String>,
    pub(super) parser_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) visibility: Option<String>,
    pub(super) is_import: bool,
    pub(super) command_evidence_status: Option<String>,
    pub(super) files: Vec<McpFileHistoryMatch>,
    pub(super) file_associations: u64,
    pub(super) matching_file_associations: u64,
    pub(super) files_truncated: bool,
    pub(super) target_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(in crate::mcp) struct McpSourceCoverageTable {
    pub(in crate::mcp) columns: Vec<String>,
    pub(in crate::mcp) rows: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(in crate::mcp) struct McpFileHistoryCoverage {
    pub(super) scope: String,
    pub(super) native_source_scan: String,
    pub(super) parser_currency: String,
    pub(super) import_coverage: String,
    pub(in crate::mcp) sources: McpSourceCoverageTable,
}

fn project_opt_field(actual: Option<&str>, reference: Option<&str>) -> Option<Option<String>> {
    if actual == reference { None } else { Some(actual.map(str::to_string)) }
}

fn project_repo_relative_field(
    actual: Option<&str>,
    primary_ref: Option<&str>,
    portable_ref: Option<&str>,
) -> Option<Option<String>> {
    if actual == primary_ref || (portable_ref.is_some() && actual == portable_ref) {
        None
    } else {
        Some(actual.map(str::to_string))
    }
}

pub(super) fn project_coverage(coverage: FileHistoryCoverage) -> McpFileHistoryCoverage {
    let rows = coverage
        .sources
        .into_iter()
        .map(|row| {
            serde_json::json!([
                row.source,
                row.registered,
                row.supports_event_backfill,
                row.indexed_sessions,
                row.imported_sessions,
                row.sessions_without_parser_state,
                row.observed_parser_versions,
            ])
        })
        .collect();
    McpFileHistoryCoverage {
        scope: coverage.scope,
        native_source_scan: coverage.native_source_scan,
        parser_currency: coverage.parser_currency,
        import_coverage: coverage.import_coverage,
        sources: McpSourceCoverageTable {
            columns: COVERAGE_COLUMNS.iter().map(|col| (*col).to_string()).collect(),
            rows,
        },
    }
}

pub(in crate::mcp) fn project_evidence(
    evidence: &FileHistoryEvidence,
    event_project: Option<&str>,
    event_target: Option<&str>,
    target_file: &FileHistoryTarget,
) -> McpFileHistoryEvidence {
    let portable_target_path = target_file.portable_path();
    let files = evidence
        .files
        .iter()
        .map(|matched| {
            let file = &matched.evidence;
            let path = (event_target != Some(file.path.as_str())).then(|| file.path.clone());
            let cwd = project_opt_field(file.cwd.as_deref(), event_project);
            let target = file.target.as_ref().map(|ft| McpFileTarget {
                absolute_path: (event_target != Some(ft.absolute_path.as_str()))
                    .then(|| ft.absolute_path.clone()),
                repo_root: project_opt_field(ft.repo_root.as_deref(), event_project),
                repo_relative_path: project_repo_relative_field(
                    ft.repo_relative_path.as_deref(),
                    target_file.path.as_deref(),
                    portable_target_path.as_deref(),
                ),
                repo_remote: project_opt_field(
                    ft.repo_remote.as_deref(),
                    target_file.repo_remote.as_deref(),
                ),
            });
            McpFileHistoryMatch {
                evidence: McpFileEvidence {
                    path,
                    operation: file.operation.clone(),
                    kind: file.kind.clone(),
                    cwd,
                    target,
                },
                match_basis: matched.match_basis.clone(),
            }
        })
        .collect();
    McpFileHistoryEvidence {
        event_ref: evidence.event_ref.clone(),
        actor: evidence.actor.clone(),
        status: evidence.status.clone(),
        message_seq: evidence.message_seq,
        tool_call_id: evidence.tool_call_id.clone(),
        source_event_id: evidence.source_event_id.clone(),
        parser_version: evidence.parser_version,
        visibility: evidence.visibility.clone(),
        is_import: evidence.is_import,
        command_evidence_status: evidence.command_evidence_status.clone(),
        files,
        file_associations: evidence.file_associations,
        matching_file_associations: evidence.matching_file_associations,
        files_truncated: evidence.files_truncated,
        target_truncated: evidence.target_truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{FileEvidence, FileEvidenceKind, FileOperation, FileTarget};

    #[test]
    fn projection_distinguishes_absent_fields_from_duplicates() {
        let target_file = FileHistoryTarget {
            path: Some("src/lib.rs".into()),
            absolute_path: Some("/tmp/wt-a/src/lib.rs".into()),
            repo_root: Some("/tmp/wt-a".into()),
            repo_remote: Some("github.com/example/project".into()),
            requested_path: "src/lib.rs".into(),
        };
        let evidence = FileHistoryEvidence {
            event_ref: "{}".into(),
            source_session_id: "src-1".into(),
            actor: "assistant".into(),
            status: None,
            message_seq: None,
            tool_call_id: None,
            source_event_id: None,
            parser_version: 1,
            visibility: None,
            is_import: false,
            command_evidence_status: None,
            files: vec![
                crate::db::search::FileHistoryMatch {
                    evidence: FileEvidence {
                        path: "/tmp/wt-a/src/lib.rs".into(),
                        operation: FileOperation::Write,
                        kind: FileEvidenceKind::Call,
                        cwd: None,
                        target: Some(FileTarget {
                            absolute_path: "/tmp/wt-a/src/lib.rs".into(),
                            repo_root: None,
                            repo_relative_path: Some("src/lib.rs".into()),
                            repo_remote: None,
                        }),
                    },
                    match_basis: "absolute_path".into(),
                },
                crate::db::search::FileHistoryMatch {
                    evidence: FileEvidence {
                        path: "/tmp/wt-a/src/lib.rs".into(),
                        operation: FileOperation::Write,
                        kind: FileEvidenceKind::Command,
                        cwd: Some("/tmp/wt-a".into()),
                        target: None,
                    },
                    match_basis: "native_absolute_path".into(),
                },
            ],
            file_associations: 2,
            matching_file_associations: 2,
            files_truncated: false,
            target_truncated: false,
        };
        let projected = project_evidence(
            &evidence,
            Some("/tmp/wt-a"),
            Some("/tmp/wt-a/src/lib.rs"),
            &target_file,
        );
        let json = serde_json::to_value(&projected).unwrap();
        assert_eq!(json["files"][0]["evidence"]["cwd"], Value::Null);
        assert_eq!(json["files"][0]["evidence"]["target"]["repo_root"], Value::Null);
        assert_eq!(json["files"][0]["evidence"]["target"]["repo_remote"], Value::Null);
        assert!(json["files"][0]["evidence"]["target"].get("repo_relative_path").is_none());
        assert!(json["files"][1]["evidence"].get("target").is_none());
        assert!(json["files"][1]["evidence"].get("cwd").is_none());
    }

    #[test]
    fn repo_relative_projection_matches_portable_windows_reference() {
        assert_eq!(
            project_repo_relative_field(
                Some("src/lib.rs"),
                Some(r"src\lib.rs"),
                Some("src/lib.rs"),
            ),
            None
        );
        assert_eq!(
            project_repo_relative_field(Some("src/lib.rs"), Some(r"src\lib.rs"), None),
            Some(Some("src/lib.rs".into()))
        );
        assert_eq!(
            project_repo_relative_field(None, Some(r"src\lib.rs"), Some("src/lib.rs")),
            Some(None)
        );
        assert_eq!(
            project_repo_relative_field(
                Some("src/other.rs"),
                Some(r"src\lib.rs"),
                Some("src/lib.rs"),
            ),
            Some(Some("src/other.rs".into()))
        );
    }
}
