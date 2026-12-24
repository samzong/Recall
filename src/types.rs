#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Role {
    User,
    Assistant,
}

impl Role {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum TokenSource {
    Observed,
    Derived,
    Estimated,
}

impl TokenSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            TokenSource::Observed => "observed",
            TokenSource::Derived => "derived",
            TokenSource::Estimated => "estimated",
        }
    }
}

impl std::str::FromStr for TokenSource {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "observed" => Ok(TokenSource::Observed),
            "derived" => Ok(TokenSource::Derived),
            "estimated" => Ok(TokenSource::Estimated),
            _ => Err(()),
        }
    }
}

impl std::str::FromStr for Role {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "user" => Ok(Role::User),
            "assistant" => Ok(Role::Assistant),
            _ => Err(()),
        }
    }
}

/// `None` means the source provided no reliable classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ThreadRole {
    Primary,
    Subagent,
}

impl ThreadRole {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ThreadRole::Primary => "primary",
            ThreadRole::Subagent => "subagent",
        }
    }
}

impl std::str::FromStr for ThreadRole {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "primary" => Ok(ThreadRole::Primary),
            "subagent" => Ok(ThreadRole::Subagent),
            _ => Err(()),
        }
    }
}

/// `Fork` alone never implies a subagent role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ParentRelation {
    Spawn,
    Fork,
    Resume,
}

impl ParentRelation {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ParentRelation::Spawn => "spawn",
            ParentRelation::Fork => "fork",
            ParentRelation::Resume => "resume",
        }
    }
}

impl std::str::FromStr for ParentRelation {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "spawn" => Ok(ParentRelation::Spawn),
            "fork" => Ok(ParentRelation::Fork),
            "resume" => Ok(ParentRelation::Resume),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ParentLink {
    pub(crate) relation: ParentRelation,
    pub(crate) source: String,
    pub(crate) source_id: String,
    #[serde(skip)]
    pub(crate) parent_action_id: Option<String>,
}

impl ParentLink {
    pub(crate) fn new(
        relation: ParentRelation,
        source: impl Into<String>,
        source_id: impl Into<String>,
    ) -> Self {
        Self {
            relation,
            source: source.into(),
            source_id: source_id.into(),
            parent_action_id: None,
        }
    }

    pub(crate) fn with_parent_action_id(mut self, parent_action_id: Option<String>) -> Self {
        self.parent_action_id = parent_action_id.and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
        self
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct SessionTopology {
    pub(crate) thread_role: Option<ThreadRole>,
    pub(crate) parents: Vec<ParentLink>,
}

#[derive(Debug, Clone)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct Session {
    pub(crate) id: String,
    pub(crate) source: String,
    pub(crate) source_id: String,
    pub(crate) title: String,
    pub(crate) directory: Option<String>,
    pub(crate) repo_remote: Option<String>,
    pub(crate) repo_slug: Option<String>,
    pub(crate) repo_name: Option<String>,
    pub(crate) started_at: i64,
    pub(crate) updated_at: Option<i64>,
    pub(crate) message_count: u32,
    pub(crate) entrypoint: Option<String>,
    pub(crate) custom_title: Option<String>,
    pub(crate) summary: Option<String>,
    pub(crate) duration_minutes: Option<u32>,
    pub(crate) source_file_path: Option<String>,
    pub(crate) is_import: bool,
    pub(crate) locations: Vec<crate::host::Location>,
    pub(crate) alternative_versions: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct Message {
    pub(crate) session_id: String,
    pub(crate) role: Role,
    pub(crate) content: String,
    pub(crate) timestamp: Option<i64>,
    pub(crate) seq: u32,
    pub(crate) response_id: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) truncated: bool,
    pub(crate) original_bytes: Option<u64>,
    pub(crate) is_compaction: bool,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            role: Role::User,
            content: String::new(),
            timestamp: None,
            seq: 0,
            response_id: None,
            model: None,
            truncated: false,
            original_bytes: None,
            is_compaction: false,
        }
    }
}

impl Message {
    #[cfg_attr(
        not(any(test, feature = "bench")),
        expect(dead_code, reason = "Ergonomic constructor for Wave 2 adapters and callers")
    )]
    pub(crate) fn new(
        session_id: impl Into<String>,
        role: Role,
        content: impl Into<String>,
        timestamp: Option<i64>,
        seq: u32,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            role,
            content: content.into(),
            timestamp,
            seq,
            ..Default::default()
        }
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters and callers")
    )]
    pub(crate) fn with_turn_meta(
        mut self,
        response_id: Option<String>,
        model: Option<String>,
    ) -> Self {
        self.response_id = response_id;
        self.model = model;
        self
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters and callers")
    )]
    pub(crate) fn with_truncation(mut self, original_bytes: Option<u64>) -> Self {
        self.truncated = true;
        self.original_bytes = original_bytes;
        self
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters and callers")
    )]
    pub(crate) fn with_compaction(mut self) -> Self {
        self.is_compaction = true;
        self
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub(crate) fn session(id: &str) -> Session {
        Session {
            id: id.into(),
            source: "codex".into(),
            source_id: id.into(),
            title: id.into(),
            ..Default::default()
        }
    }

    pub(crate) fn message(session_id: &str, role: Role, content: &str, seq: u32) -> Message {
        Message {
            session_id: session_id.into(),
            role,
            content: content.into(),
            timestamp: None,
            seq,
            ..Default::default()
        }
    }

    pub(crate) fn usage_event(key: &str) -> RawUsageEvent {
        RawUsageEvent {
            event_key: key.into(),
            event_seq: 0,
            message_seq: None,
            timestamp: 0,
            model: "test".into(),
            provider: "test".into(),
            effort: None,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            token_source: TokenSource::Observed,
            parser_version: 1,
            source_path: None,
            raw_usage_json: None,
        }
    }

    pub(crate) fn session_event(kind: &str) -> RawSessionEvent {
        RawSessionEvent {
            kind: kind.into(),
            actor: "assistant".into(),
            parser_version: 1,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) struct ExcludedCodexUsage {
    pub(crate) timestamp: i64,
    pub(crate) total: [i64; 5],
    pub(crate) last: [i64; 5],
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct RawUsageEvent {
    pub(crate) event_key: String,
    pub(crate) event_seq: u32,
    pub(crate) message_seq: Option<u32>,
    pub(crate) timestamp: i64,
    pub(crate) model: String,
    pub(crate) provider: String,
    pub(crate) effort: Option<String>,
    pub(crate) input_tokens: i64,
    pub(crate) output_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_write_tokens: i64,
    pub(crate) reasoning_tokens: i64,
    pub(crate) token_source: TokenSource,
    pub(crate) parser_version: u32,
    pub(crate) source_path: Option<String>,
    pub(crate) raw_usage_json: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EvidenceVisibility {
    Visible,
    Hidden,
    Inactive,
}

impl EvidenceVisibility {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Hidden => "hidden",
            Self::Inactive => "inactive",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "visible" => Some(Self::Visible),
            "hidden" => Some(Self::Hidden),
            "inactive" => Some(Self::Inactive),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CommandEvidenceStatus {
    Complete,
    Unsupported,
    LimitExceeded,
}

impl CommandEvidenceStatus {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Unsupported => "unsupported",
            Self::LimitExceeded => "limit_exceeded",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "complete" => Some(Self::Complete),
            "unsupported" => Some(Self::Unsupported),
            "limit_exceeded" => Some(Self::LimitExceeded),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FileEvidenceKind {
    Call,
    Observation,
    Command,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FileOperation {
    Read,
    Write,
    Delete,
    MoveFrom,
    MoveTo,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileEvidence {
    pub(crate) path: String,
    pub(crate) operation: FileOperation,
    pub(crate) kind: FileEvidenceKind,
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) target: Option<FileTarget>,
}

impl FileEvidence {
    pub(crate) fn call(path: String, operation: FileOperation, cwd: Option<String>) -> Self {
        Self { path, operation, kind: FileEvidenceKind::Call, cwd, target: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileTarget {
    pub(crate) absolute_path: String,
    pub(crate) repo_root: Option<String>,
    pub(crate) repo_relative_path: Option<String>,
    pub(crate) repo_remote: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct ImportEvent {
    #[serde(default)]
    pub(crate) command_evidence_status: Option<crate::types::CommandEvidenceStatus>,
    #[serde(default)]
    pub(crate) files: Vec<crate::types::FileEvidence>,
    pub(crate) event_seq: u32,
    #[serde(default)]
    pub(crate) timestamp: Option<i64>,
    pub(crate) kind: String,
    pub(crate) actor: String,
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    pub(crate) status: Option<String>,
    #[serde(default)]
    pub(crate) target: Option<String>,
    #[serde(default)]
    pub(crate) message_seq: Option<u32>,
    #[serde(default)]
    pub(crate) summary: Option<String>,
    #[serde(default)]
    pub(crate) source_path: Option<String>,
    #[serde(default)]
    pub(crate) source_event_id: Option<String>,
    #[serde(default)]
    pub(crate) tool_call_id: Option<String>,
    #[serde(default)]
    pub(crate) is_meta: Option<bool>,
    #[serde(default)]
    pub(crate) visibility: Option<EvidenceVisibility>,
    #[serde(default)]
    pub(crate) attrs_json: Option<String>,
    #[serde(default)]
    pub(crate) parser_version: u32,
    #[serde(skip)]
    pub(crate) exit_code: Option<i64>,
    #[serde(skip)]
    pub(crate) started_at: Option<i64>,
    #[serde(skip)]
    pub(crate) ended_at: Option<i64>,
    #[serde(skip)]
    pub(crate) error_message: Option<String>,
    #[serde(skip)]
    pub(crate) truncated: bool,
    #[serde(skip)]
    pub(crate) original_bytes: Option<u64>,
}

impl ImportEvent {
    #[cfg_attr(not(test), expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters"))]
    pub(crate) fn with_exit_code(mut self, exit_code: Option<i64>) -> Self {
        self.exit_code = exit_code;
        self
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters"))]
    pub(crate) fn with_timing(mut self, started_at: Option<i64>, ended_at: Option<i64>) -> Self {
        self.started_at = started_at;
        self.ended_at = ended_at;
        self
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters"))]
    pub(crate) fn with_error_message(mut self, error_message: Option<String>) -> Self {
        self.error_message = error_message.and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
        self
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters"))]
    pub(crate) fn with_truncation(mut self, original_bytes: Option<u64>) -> Self {
        self.truncated = true;
        self.original_bytes = original_bytes;
        self
    }
}

pub(crate) type RawSessionEvent = ImportEvent;

#[derive(Debug, Clone)]
pub(crate) struct UsageEventRecord {
    pub(crate) session_id: String,
    pub(crate) source: String,
    pub(crate) source_id: String,
    pub(crate) event_key: String,
    pub(crate) timestamp: i64,
    pub(crate) model: String,
    pub(crate) provider: String,
    pub(crate) input_tokens: i64,
    pub(crate) output_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_write_tokens: i64,
    pub(crate) reasoning_tokens: i64,
    pub(crate) token_source: String,
}

pub(crate) type SessionEventRecord = RawSessionEvent;

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct SessionUsageEventRecord {
    pub(crate) event_key: String,
    pub(crate) event_seq: u32,
    pub(crate) message_seq: Option<u32>,
    pub(crate) timestamp: i64,
    pub(crate) model: String,
    pub(crate) provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) effort: Option<String>,
    pub(crate) input_tokens: i64,
    pub(crate) output_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_write_tokens: i64,
    pub(crate) reasoning_tokens: i64,
    pub(crate) token_source: String,
    pub(crate) parser_version: u32,
    pub(crate) source_path: Option<String>,
    pub(crate) raw_usage_json: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchResult {
    pub(crate) session: Session,
    pub(crate) snippet: Option<String>,
}
