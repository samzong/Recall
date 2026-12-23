use std::fmt;

use serde::{Deserialize, Serialize};

use super::metadata::{FileScope, ModelMetadata};
use super::types::{Extensions, FinalMetrics, JsonObject};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CanonicalActionError {
    MissingMcpProvenance,
}

impl fmt::Display for CanonicalActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingMcpProvenance => {
                write!(f, "canonical mcp_tool action requires mcp provenance")
            }
        }
    }
}

impl std::error::Error for CanonicalActionError {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalAction {
    #[serde(flatten)]
    pub(crate) payload: CanonicalActionPayload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mcp: Option<CanonicalMcpProvenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) extensions: Option<Extensions>,
}

impl CanonicalAction {
    pub(crate) fn new(payload: CanonicalActionPayload) -> Self {
        Self { payload, reason: None, mcp: None, extensions: None }
    }

    pub(crate) fn mcp_tool(mcp: CanonicalMcpProvenance) -> Self {
        Self {
            payload: CanonicalActionPayload::McpTool {},
            reason: None,
            mcp: Some(mcp),
            extensions: None,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), CanonicalActionError> {
        match &self.payload {
            CanonicalActionPayload::McpTool {} if self.mcp.is_none() => {
                Err(CanonicalActionError::MissingMcpProvenance)
            }
            CanonicalActionPayload::Multi { multi } => {
                for action in &multi.actions {
                    action.validate()?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum CanonicalActionPayload {
    Multi { multi: CanonicalMultiAction },
    Subagent { subagent: CanonicalSubagent },
    MessageSend { message_send: CanonicalMessageSend },
    MessageRead { message_read: CanonicalMessageRead },
    Elicitation { elicitation: CanonicalElicitation },
    Timer { timer: CanonicalTimer },
    SyntheticContext { synthetic_context: CanonicalSyntheticContext },
    TaskStatus { task_status: CanonicalTaskStatus },
    TaskList { task_list: CanonicalTaskList },
    TaskStop { task_stop: CanonicalTaskStop },
    ShellCommand { shell_command: CanonicalShellCommand },
    ShellSendInput { shell_send_input: CanonicalShellSendInput },
    ScriptExec { script_exec: CanonicalScriptExec },
    FileRead { file_read: CanonicalFileRead },
    FileWrite { file_write: CanonicalFileWrite },
    FileSearch { file_search: CanonicalFileSearch },
    FileList { file_list: CanonicalFileList },
    FileMove { file_move: CanonicalFileMove },
    FileDelete { file_delete: CanonicalFileDelete },
    Search { search: CanonicalSearch },
    WebFetch { web_fetch: CanonicalWebFetch },
    SkillActivate { skill_activate: CanonicalSkillActivate },
    SkillReference { skill_reference: CanonicalSkillReference },
    SkillScript { skill_script: CanonicalSkillScript },
    GenerateMedia { generate_media: CanonicalGenerateMedia },
    McpTool {},
    Extension { extension: CanonicalExtension },
    ResourceDiscovery { resource_discovery: CanonicalResourceDiscovery },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalMcpProvenance {
    pub(crate) server_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) server_identifier: Option<String>,
    pub(crate) tool_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MessageParticipant {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) trajectory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) identifier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalMultiAction {
    pub(crate) actions: Vec<CanonicalAction>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalSubagent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) trajectory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) usage: Option<FinalMetrics>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalMessageSend {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sender: Option<MessageParticipant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) recipients: Vec<MessageParticipant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) broadcast: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) channel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalMessageRead {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) channel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) message_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) senders: Vec<MessageParticipant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) wait: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalElicitation {
    pub(crate) question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) requested_schema: Option<JsonObject>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalTimer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) duration_sec: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cron_expression: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expire_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) prompt: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SyntheticContextSource {
    System,
    Environment,
    Event,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalSyntheticContext {
    pub(crate) source: SyntheticContextSource,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalTaskStatus {
    pub(crate) task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) wait: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) wait_timeout_sec: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalTaskList {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) include_completed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalTaskStop {
    pub(crate) task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) signal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalShellCommand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cwd: Option<String>,
    pub(crate) command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) exit_code: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timeout_sec: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalShellSendInput {
    pub(crate) task_id: String,
    pub(crate) input: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalScriptExec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) arguments: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) exit_code: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalFileRead {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<FileScope>,
    pub(crate) path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) line_start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) line_end: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FileWriteOperation {
    Create,
    Edit,
    Append,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalFileWrite {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<FileScope>,
    pub(crate) path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) operation: Option<FileWriteOperation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) diff: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lines_added: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lines_deleted: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) before_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) after_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalFileSearch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<FileScope>,
    pub(crate) query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) directory: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) file_extensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalFileList {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<FileScope>,
    pub(crate) directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) glob_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) recurse: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalFileMove {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<FileScope>,
    pub(crate) source: String,
    pub(crate) destination: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalFileDelete {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<FileScope>,
    pub(crate) path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) recurse: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) before_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalSearch {
    pub(crate) query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalWebFetch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) method: Option<String>,
    pub(crate) url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) headers: Option<JsonObject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) request_body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) response_status: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalSkillActivate {
    pub(crate) skill_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skill_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalSkillReference {
    pub(crate) skill_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skill_identifier: Option<String>,
    pub(crate) path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalSkillScript {
    pub(crate) skill_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skill_identifier: Option<String>,
    pub(crate) script_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) arguments: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalGenerateMedia {
    pub(crate) modality: String,
    pub(crate) prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<ModelMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) candidate_count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CanonicalExtension {
    pub(crate) namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) data: Option<JsonObject>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalResourceDiscovery {
    pub(crate) query: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) types: Vec<String>,
}
