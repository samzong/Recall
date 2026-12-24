use std::collections::{HashMap, HashSet};

use anyhow::Result;

use super::actions::{build_actions, normalized_call_id};
use super::shaping::ShapedTracker;
use crate::atif::{
    ContentPart, DisjointTokens, ModelMetadata, ModifiedFieldsMap, RecallStepExt, Step,
    StepMetrics, StepRecord, StepSource, format_rfc3339_utc, insert_recall_extension,
};
use crate::types::{Message, Role, Session, SessionEventRecord, SessionUsageEventRecord};

pub(super) struct BuiltSteps {
    pub(super) records: Vec<StepRecord>,
    pub(super) total_tokens: DisjointTokens,
    pub(super) total_llm_calls: u64,
    pub(super) primary_model: Option<ModelMetadata>,
}

enum StepCandidate {
    Message {
        message: Message,
        usage: Vec<SessionUsageEventRecord>,
        events: Vec<SessionEventRecord>,
    },
    UnattachedUsage {
        usage: SessionUsageEventRecord,
        events: Vec<SessionEventRecord>,
    },
    UnattachedEvent {
        event: SessionEventRecord,
    },
}

#[derive(Default)]
struct StepUsageAggregate {
    metrics: Option<StepMetrics>,
    model: Option<ModelMetadata>,
    keys: Vec<String>,
    token_source: Option<crate::types::TokenSource>,
    parser_version: Option<u32>,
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

    for event in primary_events {
        if let Some(seq) = event.message_seq
            && let Some(&idx) = msg_index.get(&seq)
        {
            let next_msg_ts = messages[idx + 1..].iter().find_map(|msg| msg.timestamp);
            if messages[idx].role == Role::User && !event.actor.eq_ignore_ascii_case("user") {
                let next_assistant = messages.get(idx + 1).filter(|msg| {
                    msg.role == Role::Assistant
                        && match (msg.timestamp, event.timestamp) {
                            (Some(a_ts), Some(e_ts)) => a_ts <= e_ts,
                            _ => true,
                        }
                });
                if next_assistant.is_some() {
                    attached_events[idx + 1].push(event);
                } else if let Some(u_idx) = matching_intervening_usage(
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

fn matching_intervening_usage(
    event: &SessionEventRecord,
    msg_ts: Option<i64>,
    msg_usage: &[SessionUsageEventRecord],
    next_msg_ts: Option<i64>,
    unattached_usage: &[SessionUsageEventRecord],
) -> Option<usize> {
    let ev_ts = event.timestamp?;
    let msg_ceiling = msg_usage.iter().map(|usage| usage.timestamp).max().or(msg_ts);
    let in_window = |usage: &SessionUsageEventRecord| {
        msg_ts.is_none_or(|start| usage.timestamp > start)
            && next_msg_ts.is_none_or(|end| usage.timestamp <= end)
    };
    let earliest_unattached_after = unattached_usage
        .iter()
        .enumerate()
        .filter(|(_, usage)| in_window(usage) && usage.timestamp >= ev_ts)
        .min_by_key(|(_, usage)| (usage.timestamp, usage.event_seq));

    if let Some((u_idx, usage)) = earliest_unattached_after {
        if msg_ceiling.is_some_and(|ceiling| ceiling >= ev_ts && ceiling <= usage.timestamp) {
            return None;
        }
        return Some(u_idx);
    }

    if msg_ceiling.is_some_and(|ceiling| ceiling >= ev_ts) {
        return None;
    }

    unattached_usage
        .iter()
        .enumerate()
        .filter(|(_, usage)| {
            in_window(usage)
                && usage.timestamp <= ev_ts
                && msg_ceiling.is_none_or(|ceiling| usage.timestamp > ceiling)
        })
        .max_by_key(|(_, usage)| (usage.timestamp, usage.event_seq))
        .map(|(idx, _)| idx)
}

fn matching_exact_usage(
    event: &SessionEventRecord,
    unattached_usage: &[SessionUsageEventRecord],
) -> Option<usize> {
    let ev_ts = event.timestamp?;
    unattached_usage
        .iter()
        .enumerate()
        .filter(|(_, usage)| usage.timestamp == ev_ts)
        .max_by_key(|(_, usage)| usage.event_seq)
        .map(|(idx, _)| idx)
}

fn merge_chronologically(
    messages: Vec<Message>,
    attached_usage: Vec<Vec<SessionUsageEventRecord>>,
    attached_events: Vec<Vec<SessionEventRecord>>,
    unattached_usage: Vec<SessionUsageEventRecord>,
    usage_attached_events: Vec<Vec<SessionEventRecord>>,
    unattached_events: Vec<SessionEventRecord>,
) -> Vec<StepCandidate> {
    let mut msg_candidates: Vec<(Option<i64>, StepCandidate)> = Vec::with_capacity(messages.len());
    let mut last_msg_ts: Option<i64> = None;
    for ((message, usage), events) in messages.into_iter().zip(attached_usage).zip(attached_events)
    {
        if let Some(ts) = message.timestamp {
            last_msg_ts = Some(ts);
        }
        msg_candidates.push((last_msg_ts, StepCandidate::Message { message, usage, events }));
    }

    let mut unattached_timed: Vec<(i64, u8, u32, StepCandidate)> = Vec::new();
    let mut unattached_untimed: Vec<(u8, u32, StepCandidate)> = Vec::new();
    for (usage, events) in unattached_usage.into_iter().zip(usage_attached_events) {
        unattached_timed.push((
            usage.timestamp,
            0,
            usage.event_seq,
            StepCandidate::UnattachedUsage { usage, events },
        ));
    }
    for event in unattached_events {
        if let Some(ts) = event.timestamp {
            unattached_timed.push((
                ts,
                1,
                event.event_seq,
                StepCandidate::UnattachedEvent { event },
            ));
        } else {
            unattached_untimed.push((1, event.event_seq, StepCandidate::UnattachedEvent { event }));
        }
    }
    unattached_timed.sort_by_key(|(ts, kind, seq, _)| (*ts, *kind, *seq));
    unattached_untimed.sort_by_key(|(kind, seq, _)| (*kind, *seq));

    let has_any_msg_ts = msg_candidates.iter().any(|(ts, _)| ts.is_some());
    let mut merged = Vec::with_capacity(
        msg_candidates.len() + unattached_timed.len() + unattached_untimed.len(),
    );
    if !has_any_msg_ts {
        for (_, candidate) in msg_candidates {
            merged.push(candidate);
        }
        for (_, _, _, candidate) in unattached_timed {
            merged.push(candidate);
        }
        for (_, _, candidate) in unattached_untimed {
            merged.push(candidate);
        }
        return merged;
    }

    let mut pending = unattached_timed.into_iter().peekable();
    for (msg_ts, candidate) in msg_candidates {
        if let Some(ts) = msg_ts {
            while pending.peek().is_some_and(|(u_ts, _, _, _)| *u_ts < ts) {
                if let Some((_, _, _, item)) = pending.next() {
                    merged.push(item);
                }
            }
        }
        merged.push(candidate);
    }
    for (_, _, _, item) in pending {
        merged.push(item);
    }
    for (_, _, item) in unattached_untimed {
        merged.push(item);
    }
    merged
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
            let mut content = vec![ContentPart::Text {
                text: shaped_text,
                modified_fields: (!text_mods.is_empty()).then_some(text_mods),
                extensions: None,
            }];
            let (actions, event_seqs, event_parser_version) =
                build_actions(&events, folded_results, tracker, used_action_ids)?;
            for action in &actions {
                content.push(ContentPart::action(action.action_id.clone()));
            }
            let usage_agg = aggregate_step_usage(&usage)?;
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
                    raw_event_kind: None,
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

fn aggregate_step_usage(usage_events: &[SessionUsageEventRecord]) -> Result<StepUsageAggregate> {
    if usage_events.is_empty() {
        return Ok(StepUsageAggregate::default());
    }
    let mut sum = DisjointTokens::default();
    let mut model = None;
    let mut keys = Vec::with_capacity(usage_events.len());
    let mut token_source = None;
    let mut parser_version = None;
    for usage in usage_events {
        let disjoint = DisjointTokens::from_signed(
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
            usage.reasoning_tokens,
        )?;
        sum = add_disjoint(sum, disjoint)?;
        if model.is_none() {
            model = model_from_usage(usage);
        }
        if token_source.is_none() {
            token_source = usage.token_source.parse().ok();
        }
        if parser_version.is_none() && usage.parser_version > 0 {
            parser_version = Some(usage.parser_version);
        }
        keys.push(usage.event_key.clone());
    }
    Ok(StepUsageAggregate {
        metrics: Some(sum.to_step_metrics()?),
        model,
        keys,
        token_source,
        parser_version,
    })
}

fn add_disjoint(left: DisjointTokens, right: DisjointTokens) -> Result<DisjointTokens> {
    Ok(DisjointTokens {
        input_tokens: left
            .input_tokens
            .checked_add(right.input_tokens)
            .ok_or_else(|| anyhow::anyhow!("token count overflow while summing input_tokens"))?,
        output_tokens: left
            .output_tokens
            .checked_add(right.output_tokens)
            .ok_or_else(|| anyhow::anyhow!("token count overflow while summing output_tokens"))?,
        cache_read_tokens: left.cache_read_tokens.checked_add(right.cache_read_tokens).ok_or_else(
            || anyhow::anyhow!("token count overflow while summing cache_read_tokens"),
        )?,
        cache_write_tokens: left
            .cache_write_tokens
            .checked_add(right.cache_write_tokens)
            .ok_or_else(|| {
                anyhow::anyhow!("token count overflow while summing cache_write_tokens")
            })?,
        reasoning_tokens: left.reasoning_tokens.checked_add(right.reasoning_tokens).ok_or_else(
            || anyhow::anyhow!("token count overflow while summing reasoning_tokens"),
        )?,
    })
}

fn model_from_usage(usage: &SessionUsageEventRecord) -> Option<ModelMetadata> {
    let name = (!usage.model.is_empty()).then(|| usage.model.clone());
    let provider = (!usage.provider.is_empty()).then(|| usage.provider.clone());
    let reasoning_effort = usage.effort.clone().filter(|effort| !effort.is_empty());
    if name.is_none() && provider.is_none() && reasoning_effort.is_none() {
        return None;
    }
    Some(ModelMetadata { name, provider, reasoning_effort, ..ModelMetadata::default() })
}
