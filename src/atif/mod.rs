#![cfg_attr(
    not(test),
    expect(
        dead_code,
        unused_imports,
        reason = "Shared ATIF v2.0 module consumed by Wave 1 export and import"
    )
)]

pub(crate) mod action_hint;
pub(crate) mod action_map;
pub(crate) mod actions;
pub(crate) mod metadata;
pub(crate) mod recall_ext;
pub(crate) mod records;
pub(crate) mod time;
pub(crate) mod tokens;
pub(crate) mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_document;
#[cfg(test)]
mod tests_surface;

pub(crate) const ATIF_SCHEMA_VERSION: &str = "ATIF-v2.0";
pub(crate) const ATIF_DOC_TRAJECTORIES: &str = "trajectories";
pub(crate) const ATIF_DOC_EVENTS: &str = "events";
pub(crate) const RECALL_EXTENSION_KEY: &str = "io.github.recall-org.recall";

pub(crate) use action_hint::{CanonicalEventHint, recall_event_hint_from_canonical};
pub(crate) use action_map::{canonical_action_from_event, parse_mcp_tool_name};
pub(crate) use actions::{
    CanonicalAction, CanonicalActionError, CanonicalActionPayload, CanonicalElicitation,
    CanonicalExtension, CanonicalFileDelete, CanonicalFileList, CanonicalFileMove,
    CanonicalFileRead, CanonicalFileSearch, CanonicalFileWrite, CanonicalGenerateMedia,
    CanonicalMcpProvenance, CanonicalMessageRead, CanonicalMessageSend, CanonicalMultiAction,
    CanonicalResourceDiscovery, CanonicalScriptExec, CanonicalSearch, CanonicalShellCommand,
    CanonicalShellSendInput, CanonicalSkillActivate, CanonicalSkillReference, CanonicalSkillScript,
    CanonicalSubagent, CanonicalSyntheticContext, CanonicalTaskList, CanonicalTaskStatus,
    CanonicalTaskStop, CanonicalTimer, CanonicalWebFetch, FileWriteOperation, MessageParticipant,
    SyntheticContextSource,
};
pub(crate) use metadata::{
    AgentMetadata, AgentMetadataPatch, EnvironmentDefinition, FileScope, McpServerDefinition,
    ModelMetadata, SandboxMetadata, SkillDefinition, SubagentDefinition, ToolDefinition,
    VcsMetadata,
};
pub(crate) use recall_ext::{
    RecallActionExt, RecallMetaExt, RecallParentLink, RecallSessionExt, RecallStepExt,
    RecallTrajectoryExt, extract_recall_extension, insert_recall_extension,
};
pub(crate) use records::{
    AtifRecord, DocumentManifest, DocumentMeta, DocumentType, EventRecord, ExtensionPayload,
    ExtensionRecord, ManifestSessionEntry, ManifestTrajectory, ManifestTrajectoryEntry,
    ManifestTrajectoryRecord, MetaRecord, Session, SessionRecord, Step, StepRecord, StepSource,
    Trajectory, TrajectoryLineageReason, TrajectoryRecord,
};
pub(crate) use time::{TimestampError, format_rfc3339_utc, parse_rfc3339_ms};
pub(crate) use tokens::{
    DisjointTokens, InclusiveTokens, TokenConversionError, disjoint_to_inclusive,
    inclusive_to_disjoint,
};
pub(crate) use types::{
    Action, ActionExecutor, ApprovalAuthority, ApprovalDecision, ApprovalInfo, BlobReference,
    Citation, CompactionInfo, ContentPart, ErrorInfo, Extensions, FieldModification, FinalMetrics,
    GranularTokenUsage, JsonObject, MediaSource, ModifiedFieldsMap, OutputContentPart, Principal,
    ReasoningContent, RedactionInfo, StepMetrics, TruncationInfo, TruncationStrategy,
};
