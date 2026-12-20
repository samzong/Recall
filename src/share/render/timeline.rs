use super::*;

pub(super) enum RenderBlock<'a> {
    User(String, Option<&'a [SpawnCard]>),
    Assistant(Vec<AssistantSegment<'a>>),
}

pub(super) enum AssistantSegment<'a> {
    Text { content: String, suppress_legacy_logs: bool },
    LegacyTools(Vec<String>),
    StructuredTools { executions: Vec<StructuredToolExecution>, truncated: bool },
    SpawnCards(&'a [SpawnCard]),
}

pub(super) struct StructuredToolTimeline {
    pub(super) by_message: BTreeMap<u32, Vec<StructuredToolExecution>>,
    pub(super) covered_messages: HashSet<u32>,
    pub(super) result_anchors: HashSet<u32>,
    pub(super) truncated_at: Option<u32>,
}

pub(super) struct StructuredToolExecution {
    pub(super) paired: bool,
    pub(super) events: Vec<PublicToolEvent>,
}

pub(super) struct PublicToolEvent {
    pub(super) event_seq: u32,
    pub(super) message_seq: u32,
    pub(super) kind: String,
    pub(super) name: Option<String>,
    pub(super) status: Option<String>,
    pub(super) target: Option<String>,
    pub(super) summary: Option<String>,
    pub(super) tool_call_id: Option<String>,
}

pub(super) fn prepare_render_blocks<'a>(
    messages: &[Message],
    events: &[SessionEventRecord],
    legacy_user_tool_results: bool,
    sanitizer: &PathSanitizer,
    spawn_cards: &'a BTreeMap<u32, Vec<SpawnCard>>,
) -> Vec<RenderBlock<'a>> {
    let mut blocks: Vec<RenderBlock<'a>> = Vec::new();
    let mut pending_tools = Vec::new();
    let mut structured_coverage_active = false;
    let mut structured_result_active = false;
    let mut suppressed_tool_pending = false;
    let mut structured = prepare_structured_tool_timeline(messages, events, sanitizer);

    let attach_tools = |blocks: &mut Vec<RenderBlock<'a>>, pending: &mut Vec<String>| {
        if pending.is_empty() {
            return;
        }
        let tools = std::mem::take(pending);
        if let Some(RenderBlock::Assistant(segments)) = blocks.last_mut() {
            segments.push(AssistantSegment::LegacyTools(tools));
        } else {
            blocks.push(RenderBlock::Assistant(vec![AssistantSegment::LegacyTools(tools)]));
        }
    };

    let attach_structured = |blocks: &mut Vec<RenderBlock<'a>>,
                             executions: Vec<StructuredToolExecution>,
                             truncated: bool| {
        let segment = AssistantSegment::StructuredTools { executions, truncated };
        if let Some(RenderBlock::Assistant(segments)) = blocks.last_mut() {
            segments.push(segment);
        } else {
            blocks.push(RenderBlock::Assistant(vec![segment]));
        }
    };

    let attach_spawns = |blocks: &mut Vec<RenderBlock<'a>>, cards: &'a [SpawnCard]| {
        if let Some(RenderBlock::Assistant(segments)) = blocks.last_mut() {
            segments.push(AssistantSegment::SpawnCards(cards));
        } else if let Some(RenderBlock::User(_, trailing)) = blocks.last_mut() {
            *trailing = Some(cards);
        } else {
            blocks.push(RenderBlock::Assistant(vec![AssistantSegment::SpawnCards(cards)]));
        }
    };

    for message in messages {
        let (anchored, result_anchored) = structured.as_ref().map_or((false, false), |timeline| {
            (
                timeline.covered_messages.contains(&message.seq),
                timeline.result_anchors.contains(&message.seq),
            )
        });
        if anchored {
            structured_coverage_active = true;
            structured_result_active = result_anchored;
        } else if !legacy_user_tool_results {
            structured_coverage_active = false;
            structured_result_active = false;
        }
        let tool_shaped = is_tool_message(&message.content);
        match message.role {
            Role::User if suppressed_tool_pending => {
                suppressed_tool_pending = false;
            }
            Role::User if !pending_tools.is_empty() => {
                pending_tools.push(message.content.clone());
            }
            Role::User => {
                structured_coverage_active = anchored;
                structured_result_active = result_anchored;
                blocks.push(RenderBlock::User(sanitizer.sanitize(&message.content), None));
            }
            Role::Assistant if structured_coverage_active && tool_shaped => {
                attach_tools(&mut blocks, &mut pending_tools);
                suppressed_tool_pending = legacy_user_tool_results && structured_result_active;
                if let Some(RenderBlock::Assistant(segments)) = blocks.last_mut() {
                    append_assistant_text_segment(segments, message.content.clone(), true);
                } else {
                    blocks.push(RenderBlock::Assistant(vec![AssistantSegment::Text {
                        content: message.content.clone(),
                        suppress_legacy_logs: true,
                    }]));
                }
            }
            Role::Assistant if tool_shaped => {
                pending_tools.push(message.content.clone());
            }
            Role::Assistant => {
                attach_tools(&mut blocks, &mut pending_tools);
                suppressed_tool_pending = false;
                structured_coverage_active = anchored;
                structured_result_active = result_anchored;
                if let Some(RenderBlock::Assistant(segments)) = blocks.last_mut() {
                    append_assistant_text_segment(segments, message.content.clone(), anchored);
                } else {
                    blocks.push(RenderBlock::Assistant(vec![AssistantSegment::Text {
                        content: message.content.clone(),
                        suppress_legacy_logs: anchored,
                    }]));
                }
            }
        }
        if let Some(timeline) = structured.as_mut()
            && let Some(executions) = timeline.by_message.remove(&message.seq)
        {
            let truncated = timeline.truncated_at == Some(message.seq);
            attach_structured(&mut blocks, executions, truncated);
        }
        if let Some(cards) = spawn_cards.get(&message.seq) {
            attach_spawns(&mut blocks, cards.as_slice());
        }
    }
    attach_tools(&mut blocks, &mut pending_tools);
    blocks
}

pub(super) fn prepare_structured_tool_timeline(
    messages: &[Message],
    events: &[SessionEventRecord],
    sanitizer: &PathSanitizer,
) -> Option<StructuredToolTimeline> {
    let message_sequences = messages.iter().map(|message| message.seq).collect::<HashSet<_>>();
    let mut candidates = events
        .iter()
        .filter(|event| is_public_tool_event(event, &message_sequences))
        .collect::<Vec<_>>();
    candidates.sort_by_key(|event| (event.message_seq.unwrap_or_default(), event.event_seq));
    if candidates.is_empty() {
        return None;
    }

    let mut public_events = Vec::new();
    let mut text_chars = 0usize;
    let mut truncated = false;
    for candidates in candidates.chunk_by(|left, right| left.message_seq == right.message_seq) {
        if public_events.len() + candidates.len() > STRUCTURED_EVENT_LIMIT {
            truncated = true;
            break;
        }
        let group =
            candidates.iter().map(|event| public_tool_event(event, sanitizer)).collect::<Vec<_>>();
        let group_chars = group.iter().map(public_event_text_chars).sum::<usize>();
        if text_chars + group_chars > STRUCTURED_TEXT_CHAR_LIMIT {
            truncated = true;
            break;
        }
        text_chars += group_chars;
        public_events.extend(group);
    }
    if public_events.is_empty() {
        return None;
    }

    let covered_messages =
        public_events.iter().map(|event| event.message_seq).collect::<HashSet<_>>();
    let result_anchors = public_events
        .iter()
        .filter(|event| event.kind == "tool_result")
        .map(|event| event.message_seq)
        .collect::<HashSet<_>>();
    let mut relation_shapes: HashMap<String, (bool, bool)> = HashMap::new();
    for event in &public_events {
        let Some(tool_call_id) = event.tool_call_id.as_ref() else {
            continue;
        };
        let shape = relation_shapes.entry(tool_call_id.clone()).or_default();
        if event.kind == "tool_result" {
            shape.1 = true;
        } else {
            shape.0 = true;
        }
    }
    let pairable = relation_shapes
        .into_iter()
        .filter_map(|(tool_call_id, (has_call, has_result))| {
            (has_call && has_result).then_some(tool_call_id)
        })
        .collect::<HashSet<_>>();

    let mut executions = Vec::<StructuredToolExecution>::new();
    let mut paired_indexes = HashMap::<String, usize>::new();
    for event in public_events {
        let pair_id = event
            .tool_call_id
            .as_ref()
            .filter(|tool_call_id| pairable.contains(*tool_call_id))
            .cloned();
        if let Some(pair_id) = pair_id {
            if let Some(index) = paired_indexes.get(&pair_id).copied() {
                executions[index].events.push(event);
            } else {
                let index = executions.len();
                paired_indexes.insert(pair_id, index);
                executions.push(StructuredToolExecution { paired: true, events: vec![event] });
            }
        } else {
            executions.push(StructuredToolExecution { paired: false, events: vec![event] });
        }
    }

    let mut by_message = BTreeMap::<u32, Vec<StructuredToolExecution>>::new();
    for mut execution in executions {
        execution.events.sort_by_key(|event| event.event_seq);
        let message_seq = execution.events[0].message_seq;
        by_message.entry(message_seq).or_default().push(execution);
    }
    let truncated_at = if truncated { by_message.keys().next_back().copied() } else { None };
    Some(StructuredToolTimeline { by_message, covered_messages, result_anchors, truncated_at })
}

pub(super) fn is_public_tool_event(
    event: &SessionEventRecord,
    message_sequences: &HashSet<u32>,
) -> bool {
    let positioned = event.message_seq.is_some_and(|seq| message_sequences.contains(&seq));
    positioned
        && event.is_meta != Some(true)
        && !matches!(
            event.visibility,
            Some(EvidenceVisibility::Hidden | EvidenceVisibility::Inactive)
        )
        && matches!(
            event.kind.as_str(),
            "tool_call" | "tool_result" | "command" | "search" | "file_read" | "file_write"
        )
}

pub(super) fn public_tool_event(
    event: &SessionEventRecord,
    sanitizer: &PathSanitizer,
) -> PublicToolEvent {
    let target = event.target.as_deref().map(|t| sanitizer.sanitize(t));
    PublicToolEvent {
        event_seq: event.event_seq,
        message_seq: event.message_seq.unwrap_or_default(),
        kind: truncate_display_text(&event.kind, STRUCTURED_FIELD_CHAR_LIMIT),
        name: public_field(event.name.as_deref(), STRUCTURED_FIELD_CHAR_LIMIT),
        status: public_field(event.status.as_deref(), STRUCTURED_FIELD_CHAR_LIMIT),
        target: public_field(target.as_deref(), STRUCTURED_FIELD_CHAR_LIMIT),
        summary: public_event_summary(event, sanitizer),
        tool_call_id: event
            .tool_call_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .filter(|value| value.chars().count() <= STRUCTURED_FIELD_CHAR_LIMIT)
            .map(String::from),
    }
}

pub(super) fn public_event_summary(
    event: &SessionEventRecord,
    sanitizer: &PathSanitizer,
) -> Option<String> {
    if event.kind == "tool_result" || event.name.is_some() || event.target.is_some() {
        return None;
    }
    let summary = event.summary.as_deref()?.trim();
    if summary.is_empty()
        || summary.contains(['\n', '\r', '{', '}', '[', ']'])
        || summary.starts_with("<oai-")
    {
        return None;
    }
    let sanitized = sanitizer.sanitize(summary);
    Some(truncate_display_text(&sanitized, STRUCTURED_SUMMARY_CHAR_LIMIT))
}

pub(super) fn public_field(value: Option<&str>, max_chars: usize) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| truncate_display_text(value, max_chars))
}

pub(super) fn public_event_text_chars(event: &PublicToolEvent) -> usize {
    event.kind.chars().count()
        + event.name.as_deref().map_or(0, |value| value.chars().count())
        + event.status.as_deref().map_or(0, |value| value.chars().count())
        + event.target.as_deref().map_or(0, |value| value.chars().count())
        + event.summary.as_deref().map_or(0, |value| value.chars().count())
}

pub(super) fn append_assistant_text_segment(
    segments: &mut Vec<AssistantSegment<'_>>,
    content: String,
    suppress_legacy_logs: bool,
) {
    if let Some(AssistantSegment::Text {
        content: previous,
        suppress_legacy_logs: previous_suppression,
    }) = segments.last_mut()
    {
        let previous_core = assistant_text_core(previous);
        let content_core = assistant_text_core(&content);
        if !previous_core.is_empty() && previous_core == content_core {
            if content.contains("<oai-mem-citation>") && !previous.contains("<oai-mem-citation>") {
                *previous = content;
            }
            *previous_suppression |= suppress_legacy_logs;
            return;
        }
    }
    segments.push(AssistantSegment::Text { content, suppress_legacy_logs });
}

pub(super) fn assistant_text_core(text: &str) -> &str {
    text.split("<oai-mem-citation>").next().unwrap_or(text).trim()
}
