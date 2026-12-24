use std::collections::{HashMap, HashSet};

use anyhow::Result;

use super::actions::{build_actions, normalized_call_id};
use super::compaction::{
    StepCandidate, build_compaction_info, matching_exact_usage, matching_intervening_usage,
    merge_chronologically, non_empty, uses_pre_push_event_anchor,
};
use super::shaping::{ShapedTracker, record_truncation};
use super::usage::{add_disjoint, aggregate_step_usage, model_from_usage};
use crate::atif::{
    CompactionInfo, ContentPart, DisjointTokens, ModelMetadata, ModifiedFieldsMap, RecallStepExt,
    Step, StepMetrics, StepRecord, StepSource, format_rfc3339_utc, insert_recall_extension,
};
use crate::types::{Message, Role, Session, SessionEventRecord, SessionUsageEventRecord};

pub(super) struct BuiltSteps {
    pub(super) records: Vec<StepRecord>,
    pub(super) total_tokens: DisjointTokens,
    pub(super) total_llm_calls: u64,
    pub(super) primary_model: Option<ModelMetadata>,
}

pub(super) fn build_steps(
    session: &Session,
    messages: Vec<Message>,
    usage_events: Vec<SessionUsageEventRecord>,
    session_events: Vec<SessionEventRecord>,
    tracker: &ShapedTracker,
) -> Result<BuiltSteps> {
    let mut total_tokens = DisjointTokens::default();
    let mut primary_model: Option<ModelMetadata> = None;
    let total_llm_calls = usage_events.len() as u64;

    let msg_index: HashMap<u32, usize> =
        messages.iter().enumerate().map(|(idx, msg)| (msg.seq, idx)).collect();
    let mut attached_usage: Vec<Vec<SessionUsageEventRecord>> = vec![Vec::new(); messages.len()];
    let mut attached_events: Vec<Vec<SessionEventRecord>> = vec![Vec::new(); messages.len()];
    let mut unattached_usage = Vec::new();
    let mut unattached_events = Vec::new();

    for usage in usage_events {
        let disjoint = DisjointTokens::from_signed(
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
            usage.reasoning_tokens,
        )?;
        total_tokens = add_disjoint(total_tokens, disjoint)?;
        if primary_model.is_none() {
            primary_model = model_from_usage(&usage);
        }
        if let Some(seq) = usage.message_seq
            && let Some(&idx) = msg_index.get(&seq)
        {
            attached_usage[idx].push(usage);
        } else {
            unattached_usage.push(usage);
        }
    }

    if primary_model.is_none() {
        primary_model = messages
            .iter()
            .filter(|msg| msg.role == Role::Assistant)
            .find_map(|msg| non_empty(msg.model.as_deref()))
            .map(|name| ModelMetadata { name: Some(name), ..ModelMetadata::default() });
    }

    unattached_usage.sort_by_key(|usage| (usage.timestamp, usage.event_seq));
    let mut usage_attached_events: Vec<Vec<SessionEventRecord>> =
        vec![Vec::new(); unattached_usage.len()];

    let call_ids: HashSet<String> = session_events
        .iter()
        .filter(|event| event.kind != "tool_result")
        .filter_map(normalized_call_id)
        .map(str::to_owned)
        .collect();
    let mut folded_results: HashMap<String, Vec<SessionEventRecord>> = HashMap::new();
    let mut primary_events = Vec::with_capacity(session_events.len());
    for event in session_events {
        if event.kind == "tool_result"
            && let Some(call_id) = normalized_call_id(&event)
            && call_ids.contains(call_id)
        {
            folded_results.entry(call_id.to_owned()).or_default().push(event);
        } else {
            primary_events.push(event);
        }
    }

    let walk_assistant_anchors = uses_pre_push_event_anchor(&session.source);
    for event in primary_events {
        if event.kind == "compaction" {
            if let Some(seq) = event.message_seq
                && let Some(&idx) = msg_index.get(&seq)
            {
                attached_events[idx].push(event);
            } else {
                unattached_events.push(event);
            }
            continue;
        }
        if let Some(seq) = event.message_seq
            && let Some(&idx) = msg_index.get(&seq)
        {
            if event.actor.eq_ignore_ascii_case("user") {
                attached_events[idx].push(event);
            } else {
                if walk_assistant_anchors {
                    let mut target_idx = idx;
                    if let Some(ev_ts) = event.timestamp {
                        while let Some(next_msg) = messages.get(target_idx + 1) {
                            if next_msg.role != Role::Assistant {
                                break;
                            }
                            if next_msg.timestamp.is_some_and(|next_ts| next_ts <= ev_ts) {
                                target_idx += 1;
                            } else {
                                break;
                            }
                        }
                    } else if messages[idx].role == Role::User
                        && messages.get(idx + 1).is_some_and(|msg| msg.role == Role::Assistant)
                    {
                        target_idx = idx + 1;
                    }

                    if target_idx > idx {
                        if let Some(ev_ts) = event.timestamp
                            && let Some(anchor_ts) = messages[target_idx].timestamp
                            && let Some(u_idx) = unattached_usage
                                .iter()
                                .enumerate()
                                .filter(|(_, usage)| {
                                    usage.timestamp > anchor_ts && usage.timestamp <= ev_ts
                                })
                                .max_by_key(|(_, usage)| (usage.timestamp, usage.event_seq))
                                .map(|(u_idx, _)| u_idx)
                        {
                            usage_attached_events[u_idx].push(event);
                        } else {
                            attached_events[target_idx].push(event);
                        }
                        continue;
                    }
                } else if messages[idx].role == Role::User
                    && messages.get(idx + 1).is_some_and(|msg| {
                        msg.role == Role::Assistant
                            && msg.timestamp.zip(event.timestamp).is_none_or(|(a, e)| a <= e)
                    })
                {
                    attached_events[idx + 1].push(event);
                    continue;
                }

                let next_msg_ts = messages[idx + 1..].iter().find_map(|msg| msg.timestamp);
                if messages[idx].role == Role::User {
                    if let Some(u_idx) = matching_intervening_usage(
                        &event,
                        messages[idx].timestamp,
                        &[],
                        next_msg_ts,
                        &unattached_usage,
                    ) {
                        usage_attached_events[u_idx].push(event);
                    } else {
                        unattached_events.push(event);
                    }
                    continue;
                }

                if let Some(u_idx) = matching_intervening_usage(
                    &event,
                    messages[idx].timestamp,
                    &attached_usage[idx],
                    next_msg_ts,
                    &unattached_usage,
                ) {
                    usage_attached_events[u_idx].push(event);
                } else {
                    attached_events[idx].push(event);
                }
            }
        } else if let Some(u_idx) = matching_exact_usage(&event, &unattached_usage) {
            usage_attached_events[u_idx].push(event);
        } else {
            unattached_events.push(event);
        }
    }

    let ordered = merge_chronologically(
        messages,
        attached_usage,
        attached_events,
        unattached_usage,
        usage_attached_events,
        unattached_events,
    );

    let mut used_action_ids = HashSet::new();
    let mut records = Vec::with_capacity(ordered.len());
    for (idx, candidate) in ordered.into_iter().enumerate() {
        let step_id = (idx + 1) as u64;
        let step =
            materialize_step(step_id, candidate, &folded_results, tracker, &mut used_action_ids)?;
        records.push(StepRecord {
            session_id: Some(session.id.clone()),
            trajectory_id: session.id.clone(),
            step,
        });
    }

    Ok(BuiltSteps { records, total_tokens, total_llm_calls, primary_model })
}

fn materialize_step(
    step_id: u64,
    candidate: StepCandidate,
    folded_results: &HashMap<String, Vec<SessionEventRecord>>,
    tracker: &ShapedTracker,
    used_action_ids: &mut HashSet<String>,
) -> Result<Step> {
    match candidate {
        StepCandidate::Message { message, usage, events } => {
            let mut text_mods = ModifiedFieldsMap::new();
            let shaped_text = tracker.shape_string(&message.content, &mut text_mods, "text");
            if message.truncated || message.original_bytes.is_some() {
                record_truncation(&mut text_mods, "text", message.original_bytes);
            }
            let mut content = vec![ContentPart::Text {
                text: shaped_text,
                modified_fields: (!text_mods.is_empty()).then_some(text_mods),
                extensions: None,
            }];
            let (compaction_events, action_events): (Vec<_>, Vec<_>) =
                events.into_iter().partition(|event| event.kind == "compaction");
            let (actions, mut event_seqs, mut event_parser_version) =
                build_actions(&action_events, folded_results, tracker, used_action_ids)?;
            for action in &actions {
                content.push(ContentPart::action(action.action_id.clone()));
            }
            let mut step_mods = ModifiedFieldsMap::new();
            let mut compaction = None;
            for event in &compaction_events {
                event_seqs.push(event.event_seq);
                if event_parser_version.is_none() && event.parser_version > 0 {
                    event_parser_version = Some(event.parser_version);
                }
                if compaction.is_none() {
                    compaction = Some(build_compaction_info(event, tracker, &mut step_mods));
                }
            }
            if message.is_compaction {
                let info = compaction.get_or_insert_with(CompactionInfo::default);
                if info.summary.is_none() && !message.content.is_empty() {
                    info.summary =
                        Some(tracker.shape_string(&message.content, &mut step_mods, "compaction"));
                }
            }
            let usage_agg = aggregate_step_usage(&usage)?;
            let mut step_model = usage_agg.model;
            if let Some(msg_model) = non_empty(message.model.as_deref()) {
                match step_model.as_mut() {
                    Some(model) if model.name.is_none() => model.name = Some(msg_model),
                    Some(_) => {}
                    None => {
                        step_model = Some(ModelMetadata {
                            name: Some(msg_model),
                            ..ModelMetadata::default()
                        });
                    }
                }
            }
            let response_id = non_empty(message.response_id.as_deref());
            let mut metrics = usage_agg.metrics;
            if let Some(resp_id) = response_id.as_ref() {
                match metrics.as_mut() {
                    Some(existing) => existing.response_id = Some(resp_id.clone()),
                    None => {
                        metrics = Some(StepMetrics {
                            response_id: Some(resp_id.clone()),
                            ..StepMetrics::default()
                        });
                    }
                }
            }
            let mut step_ext = None;
            insert_recall_extension(
                &mut step_ext,
                &RecallStepExt {
                    message_seq: Some(message.seq),
                    event_seqs,
                    usage_event_keys: usage_agg.keys,
                    token_source: usage_agg.token_source,
                    parser_version: usage_agg.parser_version.or(event_parser_version),
                    visibility: None,
                    is_meta: None,
                    raw_event_kind: (!compaction_events.is_empty())
                        .then(|| "compaction".to_owned()),
                    response_id,
                },
            )?;
            let source = match message.role {
                Role::User => StepSource::User,
                Role::Assistant => StepSource::Agent,
            };
            Ok(Step {
                step_id,
                event_ids: Vec::new(),
                original_trajectory_id: None,
                original_trajectory_reason: None,
                source,
                agent_name: None,
                start_time: message.timestamp.and_then(|ms| format_rfc3339_utc(ms).ok()),
                end_time: None,
                model: step_model,
                compaction,
                content,
                actions,
                citations: Vec::new(),
                error: None,
                stop_reason: None,
                metrics,
                modified_fields: (!step_mods.is_empty()).then_some(step_mods),
                extensions: step_ext,
            })
        }
        StepCandidate::UnattachedUsage { usage, events } => {
            let usage_agg = aggregate_step_usage(std::slice::from_ref(&usage))?;
            let (actions, event_seqs, event_parser_version) =
                build_actions(&events, folded_results, tracker, used_action_ids)?;
            let content = actions
                .iter()
                .map(|action| ContentPart::action(action.action_id.clone()))
                .collect();
            let mut step_ext = None;
            insert_recall_extension(
                &mut step_ext,
                &RecallStepExt {
                    message_seq: None,
                    event_seqs,
                    usage_event_keys: usage_agg.keys,
                    token_source: usage_agg.token_source,
                    parser_version: usage_agg.parser_version.or(event_parser_version),
                    visibility: None,
                    is_meta: None,
                    raw_event_kind: None,
                    response_id: None,
                },
            )?;
            Ok(Step {
                step_id,
                event_ids: Vec::new(),
                original_trajectory_id: None,
                original_trajectory_reason: None,
                source: StepSource::Agent,
                agent_name: None,
                start_time: format_rfc3339_utc(usage.timestamp).ok(),
                end_time: None,
                model: usage_agg.model,
                compaction: None,
                content,
                actions,
                citations: Vec::new(),
                error: None,
                stop_reason: None,
                metrics: usage_agg.metrics,
                modified_fields: None,
                extensions: step_ext,
            })
        }
        StepCandidate::UnattachedEvent { event } => {
            if event.kind == "compaction" {
                let mut step_mods = ModifiedFieldsMap::new();
                let compaction = build_compaction_info(&event, tracker, &mut step_mods);
                let mut step_ext = None;
                insert_recall_extension(
                    &mut step_ext,
                    &RecallStepExt {
                        message_seq: None,
                        event_seqs: vec![event.event_seq],
                        usage_event_keys: Vec::new(),
                        token_source: None,
                        parser_version: (event.parser_version > 0).then_some(event.parser_version),
                        visibility: event.visibility,
                        is_meta: event.is_meta,
                        raw_event_kind: Some("compaction".to_owned()),
                        response_id: None,
                    },
                )?;
                let source = if event.actor.eq_ignore_ascii_case("user") {
                    StepSource::User
                } else if event.actor.eq_ignore_ascii_case("assistant") {
                    StepSource::Agent
                } else {
                    StepSource::System
                };
                return Ok(Step {
                    step_id,
                    event_ids: Vec::new(),
                    original_trajectory_id: None,
                    original_trajectory_reason: None,
                    source,
                    agent_name: None,
                    start_time: event
                        .started_at
                        .or(event.timestamp)
                        .and_then(|ms| format_rfc3339_utc(ms).ok()),
                    end_time: event
                        .ended_at
                        .filter(|&end| {
                            event.started_at.or(event.timestamp).is_none_or(|s| end >= s)
                        })
                        .and_then(|ms| format_rfc3339_utc(ms).ok()),
                    model: None,
                    compaction: Some(compaction),
                    content: Vec::new(),
                    actions: Vec::new(),
                    citations: Vec::new(),
                    error: None,
                    stop_reason: None,
                    metrics: None,
                    modified_fields: (!step_mods.is_empty()).then_some(step_mods),
                    extensions: step_ext,
                });
            }
            let (actions, event_seqs, parser_version) = build_actions(
                std::slice::from_ref(&event),
                folded_results,
                tracker,
                used_action_ids,
            )?;
            let content = actions
                .iter()
                .map(|action| ContentPart::action(action.action_id.clone()))
                .collect();
            let mut step_ext = None;
            insert_recall_extension(
                &mut step_ext,
                &RecallStepExt {
                    message_seq: None,
                    event_seqs,
                    usage_event_keys: Vec::new(),
                    token_source: None,
                    parser_version,
                    visibility: event.visibility,
                    is_meta: event.is_meta,
                    raw_event_kind: (!event.kind.is_empty()).then(|| event.kind.clone()),
                    response_id: None,
                },
            )?;
            let source = if event.actor.eq_ignore_ascii_case("system") {
                StepSource::System
            } else {
                StepSource::Agent
            };
            Ok(Step {
                step_id,
                event_ids: Vec::new(),
                original_trajectory_id: None,
                original_trajectory_reason: None,
                source,
                agent_name: None,
                start_time: event.timestamp.and_then(|ms| format_rfc3339_utc(ms).ok()),
                end_time: None,
                model: None,
                compaction: None,
                content,
                actions,
                citations: Vec::new(),
                error: None,
                stop_reason: None,
                metrics: None,
                modified_fields: None,
                extensions: step_ext,
            })
        }
    }
}
