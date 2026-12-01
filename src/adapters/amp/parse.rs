use serde_json::Value;

use crate::adapters::paths::file_uri_to_path;
use crate::types::Role;

pub(super) fn parse_role(role: &str) -> Option<Role> {
    match role {
        "human" | "user" => Some(Role::User),
        "agent" | "assistant" => Some(Role::Assistant),
        _ => None,
    }
}

pub(super) fn extract_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(crate::adapters::json_util::block_text)
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string(),
        _ => String::new(),
    }
}

pub(super) fn env_cwd(env: Option<&Value>) -> Option<String> {
    let env = env?;
    if let Some(cwd) =
        string_path(env.get("cwd")).or_else(|| file_uri_value_to_path(env.get("workingDirectory")))
    {
        return Some(cwd);
    }
    if let Some(cwd) = env_cwd(env.get("initial")) {
        return Some(cwd);
    }
    let trees = env.get("trees").and_then(Value::as_array)?;
    for tree in trees {
        if let Some(cwd) =
            string_path(tree.get("cwd")).or_else(|| file_uri_value_to_path(tree.get("uri")))
        {
            return Some(cwd);
        }
    }
    None
}

fn file_uri_value_to_path(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).and_then(file_uri_to_path)
}

fn string_path(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}
