use super::*;

pub(crate) struct ParsedConversation {
    pub(crate) messages: Vec<RawMessage>,
    pub(crate) usage_events: Vec<RawUsageEvent>,
    pub(crate) events: Vec<RawSessionEvent>,
    pub(super) cwd: Option<String>,
    pub(super) custom_title: Option<String>,
    pub(super) summary: Option<String>,
    pub(super) first_ts: Option<i64>,
    pub(super) last_ts: Option<i64>,
    pub(super) session_id: Option<String>,
    pub(super) parent_agent_id: Option<String>,
    pub(super) parent_tool_use_id: Option<String>,
}

#[derive(Default)]
struct SubagentMeta {
    pub(super) description: Option<String>,
    pub(super) parent_agent_id: Option<String>,
    pub(super) tool_use_id: Option<String>,
    pub(super) raw_json: Option<String>,
}

fn read_claude_subagent_meta(path: &Path) -> SubagentMeta {
    let meta_path = path.with_extension("meta.json");
    let Ok(content) =
        fs::read_to_string(&meta_path).inspect_err(crate::adapters::scan_cache::check_io)
    else {
        return SubagentMeta::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&content)
        .inspect_err(|_| crate::adapters::scan_cache::incomplete_read())
    else {
        return SubagentMeta::default();
    };
    let trimmed = |key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    SubagentMeta {
        description: trimmed("description"),
        parent_agent_id: trimmed("parentAgentId"),
        tool_use_id: trimmed("toolUseId"),
        raw_json: Some(v.to_string()),
    }
}

pub(crate) fn parse_conversation_jsonl(
    path: &Path,
    fallback_timestamp: i64,
    include_events: bool,
) -> anyhow::Result<ParsedConversation> {
    let file = fs::File::open(path)?;
    let reader = BufReader::new(file);
    let is_subagent_file = path.components().any(|c| c.as_os_str() == "subagents");
    let subagent_meta =
        if is_subagent_file { read_claude_subagent_meta(path) } else { SubagentMeta::default() };
    let mut messages = Vec::new();
    let mut usage_events: Vec<RawUsageEvent> = Vec::new();
    let mut events = Vec::new();
    let mut usage_index: HashMap<String, usize> = HashMap::new();
    let mut cwd: Option<String> = None;
    let mut effective_cwd: Option<String> = None;
    let mut custom_title = None;
    let mut generated_title = None;
    let mut summary: Option<String> = None;
    let mut first_ts: Option<i64> = None;
    let mut last_ts: Option<i64> = None;
    let mut session_id: Option<String> = None;
    let mut row_parent_tool_use_id: Option<String> = None;
    let mut last_visible_message_seq: Option<u32> = None;
    let source_path = path.to_string_lossy().to_string();

    for item in jsonl_indexed(reader.lines()) {
        let (line_index, v) = item?;

        if cwd.is_none()
            && let Some(c) = v.get("cwd").and_then(|s| s.as_str())
            && !c.is_empty()
        {
            cwd = Some(c.to_string());
        }

        if session_id.is_none()
            && let Some(sid) = v.get("sessionId").and_then(|s| s.as_str())
            && !sid.is_empty()
        {
            session_id = Some(sid.to_string());
        }

        if is_subagent_file && row_parent_tool_use_id.is_none() {
            row_parent_tool_use_id = ["parentToolUseId", "parent_tool_use_id", "toolUseId"]
                .into_iter()
                .find_map(|k| trimmed_json_str(v.get(k)))
                .map(str::to_string);
        }

        let msg_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");

        if matches!(msg_type, "custom-title" | "ai-title" | "title") {
            let field = |key: &str| v.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty());
            let (slot, title) = if msg_type == "custom-title" {
                (&mut custom_title, field("customTitle").or_else(|| field("title")))
            } else {
                (
                    &mut generated_title,
                    field("aiTitle").or_else(|| field("title")).or_else(|| field("customTitle")),
                )
            };
            if let Some(title) = title {
                *slot = Some(title.to_string());
            }
            continue;
        }
        if msg_type == "summary"
            && summary.is_none()
            && let Some(s) = v.get("summary").and_then(|t| t.as_str())
        {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                summary = Some(trimmed.to_string());
            }
            continue;
        }

        if msg_type == "system"
            && v.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
        {
            let timestamp = rfc3339_ms(v.get("timestamp"));
            if let Some(ts) = timestamp {
                first_ts = Some(first_ts.map_or(ts, |f| f.min(ts)));
                last_ts = Some(last_ts.map_or(ts, |l| l.max(ts)));
            }
            if include_events {
                collect_claude_compact_boundary(
                    &v,
                    timestamp,
                    &source_path,
                    line_index,
                    &mut events,
                );
            }
            continue;
        }

        match msg_type {
            "user" | "assistant" => {}
            _ => continue,
        }

        let is_compact_summary =
            v.get("isCompactSummary").and_then(Value::as_bool).unwrap_or(false);
        let is_sidechain = v.get("isSidechain").and_then(Value::as_bool).unwrap_or(false);
        let effective_sidechain = is_sidechain && !is_subagent_file;
        let is_meta = v.get("isMeta").and_then(Value::as_bool);
        let is_machinery = is_compact_summary || effective_sidechain || is_meta == Some(true);

        let role = if msg_type == "user" { Role::User } else { Role::Assistant };

        let Some(message) = v.get("message") else {
            continue;
        };

        let text = claude_visible_content(message.get("content"));
        let timestamp = rfc3339_ms(v.get("timestamp"));

        let message_seq = if !is_machinery && !text.is_empty() {
            Some(crate::adapters::sequence(messages.len()))
        } else {
            None
        };

        if role == Role::Assistant
            && let Some(event) = extract_claude_usage_event(
                &v,
                message,
                timestamp.unwrap_or(fallback_timestamp),
                crate::adapters::sequence(line_index),
                message_seq,
                &source_path,
            )
        {
            if let Some(existing_index) = usage_index.get(&event.event_key).copied() {
                merge_claude_usage_event(&mut usage_events[existing_index], event);
            } else {
                usage_index.insert(event.event_key.clone(), usage_events.len());
                usage_events.push(event);
            }
        }

        if !is_machinery
            && let Some(value) = v.get("cwd").and_then(Value::as_str).filter(|cwd| !cwd.is_empty())
        {
            effective_cwd = Some(value.to_string());
        }

        if include_events {
            collect_claude_content_events(
                message.get("content"),
                &ClaudeContentEventContext {
                    role: role.clone(),
                    timestamp,
                    source_path: &source_path,
                    line_index,
                    prior_message_seq: if is_machinery { None } else { last_visible_message_seq },
                    current_message_seq: message_seq,
                    is_meta,
                    cwd: v
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|value| !value.trim().is_empty())
                        .or(effective_cwd.as_deref()),
                    visibility: is_machinery.then_some(EvidenceVisibility::Hidden),
                    tool_use_result: v.get("toolUseResult"),
                },
                &mut events,
            );
        }

        if is_compact_summary || is_meta == Some(true) {
            if include_events {
                collect_claude_meta_event(
                    message.get("content"),
                    &role,
                    timestamp,
                    &source_path,
                    line_index,
                    is_compact_summary,
                    &mut events,
                );
            }
            continue;
        }

        if effective_sidechain {
            continue;
        }

        if let Some(ts) = timestamp {
            if first_ts.is_none_or(|f| ts < f) {
                first_ts = Some(ts);
            }
            if last_ts.is_none_or(|l| ts > l) {
                last_ts = Some(ts);
            }
        }

        if !text.is_empty() {
            let mut msg = RawMessage::new(role.clone(), text, timestamp);
            if role == Role::Assistant {
                msg.response_id = [message.get("id"), v.get("requestId"), v.get("requestRef")]
                    .into_iter()
                    .find_map(trimmed_json_str)
                    .map(str::to_string);
                msg.model = trimmed_json_str(message.get("model")).map(str::to_string);
            }
            (msg.truncated, msg.original_bytes) = truncation_meta(&[message, &v]);
            messages.push(msg);
        }
        if claude_content_has_visible_text(message.get("content")) {
            last_visible_message_seq = message_seq;
        }
    }

    let custom_title = custom_title.or(generated_title).or(subagent_meta.description);
    let parent_tool_use_id = subagent_meta.tool_use_id.clone().or(row_parent_tool_use_id);

    if include_events && let Some(tool_use_id) = subagent_meta.tool_use_id {
        let meta_path = path.with_extension("meta.json");
        let mut event = session_events::EventContext {
            event_seq: crate::adapters::sequence(events.len()),
            timestamp: first_ts,
            source_path: Some(meta_path.to_string_lossy().to_string()),
            source_event_id: Some("meta".to_string()),
            message_seq: None,
            parser_version: EVENT_PARSER_VERSION,
        }
        .event("native_record", "system");
        event.name = Some("subagent_meta".to_string());
        event.tool_call_id = Some(tool_use_id);
        event.is_meta = Some(true);
        event.visibility = Some(EvidenceVisibility::Hidden);
        event.attrs_json = subagent_meta.raw_json;
        events.push(event);
    }

    Ok(ParsedConversation {
        messages,
        usage_events,
        events,
        cwd,
        custom_title,
        summary,
        first_ts,
        last_ts,
        session_id,
        parent_agent_id: subagent_meta.parent_agent_id,
        parent_tool_use_id,
    })
}

pub(super) fn claude_topology(
    path: &Path,
    own_source_id: &str,
    parent_session_id: Option<&str>,
    parent_agent_id: Option<&str>,
) -> (Option<ThreadRole>, Vec<ParentLink>) {
    if !path.components().any(|c| c.as_os_str() == "subagents") {
        return (Some(ThreadRole::Primary), Vec::new());
    }
    let normalized_agent = parent_agent_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| if id.starts_with("agent-") { id.to_string() } else { format!("agent-{id}") });
    let parent =
        normalized_agent.as_deref().filter(|parent| *parent != own_source_id).or_else(|| {
            parent_session_id
                .map(str::trim)
                .filter(|parent| !parent.is_empty() && *parent != own_source_id)
        });
    let parents = parent.map_or_default(|parent| {
        vec![ParentLink {
            relation: ParentRelation::Spawn,
            source: "claude-code".to_string(),
            source_id: parent.to_string(),
            parent_action_id: None,
        }]
    });
    (Some(ThreadRole::Subagent), parents)
}
