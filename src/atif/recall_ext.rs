use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::RECALL_EXTENSION_KEY;
use super::types::{Extensions, JsonObject};
use crate::types::{
    CommandEvidenceStatus, EvidenceVisibility, FileEvidence, ParentLink, ParentRelation,
    ThreadRole, TokenSource,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecallParentLink {
    pub(crate) relation: ParentRelation,
    pub(crate) source: String,
    pub(crate) source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) parent_action_id: Option<String>,
}

impl From<&ParentLink> for RecallParentLink {
    fn from(link: &ParentLink) -> Self {
        Self {
            relation: link.relation,
            source: link.source.clone(),
            source_id: link.source_id.clone(),
            parent_action_id: link.parent_action_id.clone(),
        }
    }
}

impl From<ParentLink> for RecallParentLink {
    fn from(link: ParentLink) -> Self {
        Self {
            relation: link.relation,
            source: link.source,
            source_id: link.source_id,
            parent_action_id: link.parent_action_id,
        }
    }
}

impl From<RecallParentLink> for ParentLink {
    fn from(link: RecallParentLink) -> Self {
        Self {
            relation: link.relation,
            source: link.source,
            source_id: link.source_id,
            parent_action_id: link.parent_action_id,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecallMetaExt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) exporter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) recall_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fidelity: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecallSessionExt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) repo_remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) repo_slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) repo_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) entrypoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) custom_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) duration_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) local_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thread_role: Option<ThreadRole>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) parents: Vec<RecallParentLink>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RecallTrajectoryExt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thread_role: Option<ThreadRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) git_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) head_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) git_observations: Vec<JsonObject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) schema_version: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecallStepExt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) message_seq: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) event_seqs: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) usage_event_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token_source: Option<TokenSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) parser_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) visibility: Option<EvidenceVisibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) is_meta: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) raw_event_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) response_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecallActionExt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) event_seq: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) command_evidence_status: Option<CommandEvidenceStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) files: Vec<FileEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tool_call_id: Option<String>,
}

pub(crate) fn insert_recall_extension<T: Serialize>(
    extensions: &mut Option<Extensions>,
    value: &T,
) -> serde_json::Result<()> {
    let encoded = serde_json::to_value(value)?;
    let serde_json::Value::Object(map) = encoded else {
        return Err(serde::ser::Error::custom("Recall extension must serialize to a JSON object"));
    };
    if map.is_empty() {
        return Ok(());
    }
    extensions.get_or_insert_with(BTreeMap::new).insert(RECALL_EXTENSION_KEY.to_owned(), map);
    Ok(())
}

pub(crate) fn extract_recall_extension<T: DeserializeOwned>(
    extensions: Option<&Extensions>,
) -> serde_json::Result<Option<T>> {
    let Some(map) = extensions.and_then(|ext| ext.get(RECALL_EXTENSION_KEY)) else {
        return Ok(None);
    };
    serde_json::from_value(serde_json::Value::Object(map.clone())).map(Some)
}
