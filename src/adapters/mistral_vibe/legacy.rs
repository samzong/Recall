use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::adapters::file_scan::FileScanEntry;
use crate::adapters::json_util::usage_json_i64;

use super::storage;

pub(super) fn parents(entries: &[FileScanEntry]) -> BTreeMap<String, PathBuf> {
    let metadata = entries
        .iter()
        .filter(|entry| !entry.stat_target.parent().is_some_and(|p| p.join("CURRENT").exists()))
        .filter_map(|entry| storage::read_json(&entry.stat_target).ok().map(|meta| (entry, meta)))
        .collect::<Vec<_>>();
    let paths = metadata
        .iter()
        .map(|(entry, _)| (entry.session_id.as_str(), &entry.stat_target))
        .collect::<BTreeMap<_, _>>();
    metadata
        .iter()
        .filter_map(|(entry, meta)| {
            let parent = meta.get("parent_session_id")?.as_str()?;
            if parent == entry.session_id {
                return None;
            }
            Some((entry.session_id.clone(), (*paths.get(parent)?).clone()))
        })
        .collect()
}

pub(super) fn usage(meta: &Value, parent: Option<&Path>) -> anyhow::Result<Option<Value>> {
    let Some(mut stats) = meta.get("stats").cloned() else { return Ok(None) };
    let Some(parent) = parent else { return Ok(Some(stats)) };
    let parent = storage::read_json(parent)?;
    anyhow::ensure!(
        parent.get("session_id") == meta.get("parent_session_id"),
        "Vibe parent identity changed"
    );
    for key in ["session_prompt_tokens", "session_completion_tokens", "session_cached_tokens"] {
        let count = |value: &Value| match value.get(key) {
            None | Some(Value::Null) if key == "session_cached_tokens" => Some(0),
            value => usage_json_i64(value).filter(|n| *n >= 0),
        };
        let Some((child, parent)) = count(&stats).zip(count(&parent["stats"])) else {
            return Ok(None);
        };
        let Some(delta) = child.checked_sub(parent).filter(|n| *n >= 0) else {
            return Ok(meta.get("stats").cloned());
        };
        stats[key] = Value::from(delta);
    }
    if usage_json_i64(stats.get("session_cached_tokens"))
        .zip(usage_json_i64(stats.get("session_prompt_tokens")))
        .is_some_and(|(cache, input)| cache > input)
    {
        return Ok(meta.get("stats").cloned());
    }
    Ok(Some(stats))
}
