use super::*;

pub(crate) fn probe_invocation_nonce(
    nonce: &str,
    budget: InvocationProbeBudget,
) -> anyhow::Result<ProviderInvocationProbe> {
    let claude_dirs = resolve_claude_dirs()?;
    Ok(probe_invocation_nonce_in(&claude_dirs, nonce, budget))
}

pub(super) fn probe_invocation_nonce_in(
    claude_dirs: &[PathBuf],
    nonce: &str,
    budget: InvocationProbeBudget,
) -> ProviderInvocationProbe {
    let entries =
        claude_dirs.iter().flat_map(|claude_dir| collect_invocation_entries(claude_dir)).collect();
    probe_recent_files(nonce, entries, budget, |value, nonce| {
        Ok(claude_invocation_input(value, nonce))
    })
}

fn collect_invocation_entries(claude_dir: &Path) -> Vec<FileScanEntry> {
    let mut entries = Vec::new();
    for root in [claude_dir.join("projects"), claude_dir.join("transcripts")] {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(root).into_iter().filter_map(Result::ok) {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("jsonl")
                || !path.is_file()
            {
                continue;
            }
            let Some(session_id) = transcript_source_id(path) else {
                continue;
            };
            entries.push(FileScanEntry {
                session_id,
                stat_target: path.to_path_buf(),
                directory: None,
            });
        }
    }
    entries
}

fn claude_invocation_input(value: &Value, nonce: &str) -> bool {
    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return false;
    }
    let Some(content) =
        value.get("message").and_then(|message| message.get("content")).and_then(Value::as_array)
    else {
        return false;
    };
    content.iter().any(|item| {
        item.get("type").and_then(Value::as_str) == Some("tool_use")
            && item.get("name").and_then(Value::as_str).is_some_and(is_discovery_tool)
            && item.get("input").is_some_and(|input| nonce_matches_input(input, nonce))
    })
}
