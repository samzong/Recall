use super::actions::{CanonicalAction, CanonicalActionPayload};
use crate::types::{FileEvidence, FileOperation};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CanonicalEventHint {
    pub(crate) kind: &'static str,
    pub(crate) target: Option<String>,
    pub(crate) files: Vec<FileEvidence>,
}

pub(crate) fn recall_event_hint_from_canonical(canonical: &CanonicalAction) -> CanonicalEventHint {
    let mut files = Vec::new();
    collect_canonical_files(canonical, &mut files);
    let (kind, target) = match &canonical.payload {
        CanonicalActionPayload::ShellCommand { shell_command } => {
            ("command", Some(shell_command.command.clone()))
        }
        CanonicalActionPayload::ShellSendInput { shell_send_input } => {
            ("command", Some(shell_send_input.task_id.clone()))
        }
        CanonicalActionPayload::ScriptExec { script_exec } => {
            ("command", script_exec.path.clone().or_else(|| script_exec.language.clone()))
        }
        CanonicalActionPayload::FileRead { file_read } => {
            ("file_read", Some(file_read.path.clone()))
        }
        CanonicalActionPayload::FileWrite { file_write } => {
            ("file_write", Some(file_write.path.clone()))
        }
        CanonicalActionPayload::FileDelete { file_delete } => {
            ("file_write", Some(file_delete.path.clone()))
        }
        CanonicalActionPayload::FileMove { file_move } => {
            ("file_write", Some(file_move.destination.clone()))
        }
        CanonicalActionPayload::FileSearch { file_search } => {
            ("search", Some(file_search.query.clone()))
        }
        CanonicalActionPayload::FileList { file_list } => {
            ("search", Some(file_list.directory.clone()))
        }
        CanonicalActionPayload::Search { search } => ("search", Some(search.query.clone())),
        CanonicalActionPayload::WebFetch { web_fetch } => {
            ("tool_call", Some(web_fetch.url.clone()))
        }
        CanonicalActionPayload::Subagent { subagent } => {
            ("tool_call", subagent.trajectory_id.clone().or_else(|| subagent.agent_name.clone()))
        }
        CanonicalActionPayload::SkillActivate { skill_activate } => {
            ("tool_call", Some(skill_activate.skill_name.clone()))
        }
        CanonicalActionPayload::SkillReference { skill_reference } => {
            ("file_read", Some(skill_reference.path.clone()))
        }
        CanonicalActionPayload::SkillScript { skill_script } => {
            ("command", Some(skill_script.script_name.clone()))
        }
        CanonicalActionPayload::Multi { multi } => {
            let first = multi.actions.first().map(recall_event_hint_from_canonical);
            match first {
                Some(hint) => (hint.kind, hint.target),
                None => ("tool_call", None),
            }
        }
        CanonicalActionPayload::McpTool {} => {
            let target =
                canonical.mcp.as_ref().map(|mcp| format!("{}:{}", mcp.server_name, mcp.tool_name));
            ("tool_call", target)
        }
        CanonicalActionPayload::MessageSend { message_send } => (
            "tool_call",
            message_send.channel_id.clone().or_else(|| message_send.thread_id.clone()),
        ),
        CanonicalActionPayload::MessageRead { message_read } => (
            "tool_call",
            message_read.channel_id.clone().or_else(|| message_read.thread_id.clone()),
        ),
        CanonicalActionPayload::Elicitation { elicitation } => {
            ("tool_call", Some(elicitation.question.clone()))
        }
        CanonicalActionPayload::Timer { timer } => {
            ("tool_call", timer.cron_expression.clone().or_else(|| timer.prompt.clone()))
        }
        CanonicalActionPayload::SyntheticContext { .. }
        | CanonicalActionPayload::TaskList { .. } => ("tool_call", None),
        CanonicalActionPayload::TaskStatus { task_status } => {
            ("tool_call", Some(task_status.task_id.clone()))
        }
        CanonicalActionPayload::TaskStop { task_stop } => {
            ("tool_call", Some(task_stop.task_id.clone()))
        }
        CanonicalActionPayload::GenerateMedia { generate_media } => {
            ("tool_call", Some(generate_media.modality.clone()))
        }
        CanonicalActionPayload::Extension { extension } => {
            ("tool_call", Some(extension.namespace.clone()))
        }
        CanonicalActionPayload::ResourceDiscovery { resource_discovery } => {
            ("search", Some(resource_discovery.query.clone()))
        }
    };
    CanonicalEventHint { kind, target, files }
}

fn collect_canonical_files(canonical: &CanonicalAction, out: &mut Vec<FileEvidence>) {
    match &canonical.payload {
        CanonicalActionPayload::FileRead { file_read } => {
            out.push(FileEvidence::call(file_read.path.clone(), FileOperation::Read, None));
        }
        CanonicalActionPayload::FileWrite { file_write } => {
            out.push(FileEvidence::call(file_write.path.clone(), FileOperation::Write, None));
        }
        CanonicalActionPayload::FileDelete { file_delete } => {
            out.push(FileEvidence::call(file_delete.path.clone(), FileOperation::Delete, None));
        }
        CanonicalActionPayload::FileMove { file_move } => {
            out.push(FileEvidence::call(file_move.source.clone(), FileOperation::MoveFrom, None));
            out.push(FileEvidence::call(
                file_move.destination.clone(),
                FileOperation::MoveTo,
                None,
            ));
        }
        CanonicalActionPayload::Multi { multi } => {
            for child in &multi.actions {
                collect_canonical_files(child, out);
            }
        }
        _ => {}
    }
}
