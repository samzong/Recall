use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::adapters::file_scan::FileScanEntry;
use crate::adapters::json_util::usage_json_i64;

use super::storage;

pub(super) fn parents(entries: &[FileScanEntry]) -> BTreeMap<String, (String, PathBuf)> {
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
            Some((entry.session_id.clone(), (parent.to_string(), (*paths.get(parent)?).clone())))
        })
        .collect()
}

fn stat_count(stats: &Value, key: &str) -> Option<i64> {
    match stats.get(key) {
        None | Some(Value::Null) if key == "session_cached_tokens" => Some(0),
        value => usage_json_i64(value).filter(|n| *n >= 0),
    }
}

pub(super) fn usage(meta: &Value, parent: Option<&Path>) -> anyhow::Result<Option<Value>> {
    let Some(mut stats) = meta.get("stats").cloned() else { return Ok(None) };
    let (Some(child_prompt), Some(child_completion), Some(child_cached)) = (
        stat_count(&stats, "session_prompt_tokens"),
        stat_count(&stats, "session_completion_tokens"),
        stat_count(&stats, "session_cached_tokens"),
    ) else {
        return Ok(None);
    };
    if child_cached > child_prompt || child_prompt.checked_add(child_completion).is_none() {
        return Ok(None);
    }
    let Some(parent) = parent else { return Ok(Some(stats)) };
    let parent = storage::read_json(parent)?;
    anyhow::ensure!(
        parent.get("session_id") == meta.get("parent_session_id"),
        "Vibe parent identity changed"
    );
    let Some(parent_stats) = parent.get("stats").filter(|value| !value.is_null()) else {
        return Ok(Some(stats));
    };
    let (Some(parent_prompt), Some(parent_completion), Some(parent_cached)) = (
        stat_count(parent_stats, "session_prompt_tokens"),
        stat_count(parent_stats, "session_completion_tokens"),
        stat_count(parent_stats, "session_cached_tokens"),
    ) else {
        return Ok(None);
    };
    for (key, child_val, parent_val) in [
        ("session_prompt_tokens", child_prompt, parent_prompt),
        ("session_completion_tokens", child_completion, parent_completion),
        ("session_cached_tokens", child_cached, parent_cached),
    ] {
        let Some(delta) = child_val.checked_sub(parent_val).filter(|n| *n >= 0) else {
            return Ok(meta.get("stats").cloned());
        };
        stats[key] = Value::from(delta);
    }
    if stat_count(&stats, "session_cached_tokens")
        .zip(stat_count(&stats, "session_prompt_tokens"))
        .is_some_and(|(cache, input)| cache > input)
    {
        return Ok(meta.get("stats").cloned());
    }
    Ok(Some(stats))
}
