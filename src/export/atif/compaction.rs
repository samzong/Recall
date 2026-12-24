use super::shaping::{ShapedTracker, record_truncation};
use crate::atif::{CompactionInfo, ModifiedFieldsMap};
use crate::types::{Message, SessionEventRecord, SessionUsageEventRecord};

pub(super) enum StepCandidate {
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

pub(super) fn non_empty(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn build_compaction_info(
    event: &SessionEventRecord,
    tracker: &ShapedTracker,
    step_mods: &mut ModifiedFieldsMap,
) -> CompactionInfo {
    let attrs = event
        .attrs_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
    let obj = attrs.as_ref().and_then(serde_json::Value::as_object);
    let str_field = |key: &str| {
        obj.and_then(|m| m.get(key))
            .and_then(serde_json::Value::as_str)
            .and_then(|value| non_empty(Some(value)))
    };
    let u64_field = |key: &str| obj.and_then(|m| m.get(key)).and_then(serde_json::Value::as_u64);
    let raw_summary = non_empty(event.summary.as_deref()).or_else(|| str_field("summary"));
    let summary = tracker.shape_opt_string(raw_summary.as_deref(), step_mods, "compaction");
    if event.truncated || event.original_bytes.is_some() {
        record_truncation(step_mods, "compaction", event.original_bytes);
    }
    CompactionInfo {
        trigger: str_field("trigger"),
        boundary: str_field("boundary"),
        event_id_start: str_field("event_id_start"),
        event_id_end: str_field("event_id_end"),
        step_id_start: u64_field("step_id_start").filter(|&v| v >= 1),
        step_id_end: u64_field("step_id_end").filter(|&v| v >= 1),
        summary,
        tokens_before: u64_field("tokens_before"),
        tokens_after: u64_field("tokens_after"),
        compaction_trajectory_id: str_field("compaction_trajectory_id"),
        extensions: None,
    }
}

pub(super) fn merge_chronologically(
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

pub(super) fn uses_pre_push_event_anchor(source: &str) -> bool {
    matches!(
        source,
        "gemini-cli"
            | "qwen-code"
            | "amp"
            | "pi"
            | "omp"
            | "prime-agent"
            | "gjc"
            | "kimchi"
            | "senpi"
            | "stepcode"
            | "rx-agent"
            | "droid"
            | "deepseek-harness"
            | "antigravity"
            | "antigravity-cli"
            | "copilot-chat"
            | "kiro-cli"
    )
}

pub(super) fn matching_intervening_usage(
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

pub(super) fn matching_exact_usage(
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
