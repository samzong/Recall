use std::collections::HashSet;

use anyhow::{Result, anyhow};

use crate::atif::{
    Action, CanonicalActionPayload, ContentPart, DisjointTokens, FinalMetrics, InclusiveTokens,
    ModelMetadata, OutputContentPart, RecallActionExt, RecallSessionExt, RecallStepExt,
    SessionRecord, Step, StepMetrics, StepRecord, StepSource, Trajectory, extract_recall_extension,
    parse_rfc3339_ms, recall_event_hint_from_canonical,
};
use crate::types::{Message, RawSessionEvent, RawUsageEvent, Role, TokenSource};

pub(super) struct InheritedUsageFilter {
    pub(super) is_full_mode_child: bool,
    pub(super) skip_step_id_through: Option<u64>,
    pub(super) parent_response_ids: HashSet<String>,
    pub(super) in_file_trajectories: HashSet<String>,
}

pub(super) struct StepMapContext<'a> {
    pub(super) session_uuid: &'a str,
    pub(super) source: &'a str,
    pub(super) trajectory_id: &'a str,
    pub(super) traj: &'a Trajectory,
    pub(super) parent_session: Option<&'a SessionRecord>,
    pub(super) traj_count_for_session: usize,
    pub(super) session_ext: Option<&'a RecallSessionExt>,
    pub(super) steps: &'a [StepRecord],
    pub(super) started_at: i64,
    pub(super) updated_at: Option<i64>,
    pub(super) inherited_usage: &'a InheritedUsageFilter,
}

struct UsageBuildInput<'a> {
    source: &'a str,
    event_key: String,
    event_seq: u32,
    message_seq: Option<u32>,
    timestamp: i64,
    step_model: Option<&'a ModelMetadata>,
    agent_model: Option<&'a ModelMetadata>,
    disjoint: DisjointTokens,
    token_source: TokenSource,
    ext_parser_version: Option<u32>,
    source_path: Option<String>,
}

struct ActionMapInput<'a> {
    trajectory_id: &'a str,
    step: &'a Step,
    step_ext: Option<&'a RecallStepExt>,
    action: &'a Action,
    message_seq: Option<u32>,
    step_ts: Option<i64>,
    source_path: Option<&'a str>,
}

pub(super) fn map_steps_and_metrics(
    ctx: &StepMapContext<'_>,
) -> Result<(Vec<Message>, Vec<RawUsageEvent>, Vec<RawSessionEvent>)> {
    let mut messages = Vec::new();
    let mut usage_events = Vec::new();
    let mut events = Vec::new();

    let mut used_message_seqs = HashSet::new();
    let mut next_message_seq: u32 = 0;
    let mut used_usage_keys = HashSet::new();
    let mut next_usage_seq: u32 = 0;
    let mut used_event_seqs = HashSet::new();
    let mut next_event_seq: u32 = 0;

    for step_record in ctx.steps {
        let step = &step_record.step;
        let step_ext: Option<RecallStepExt> = extract_recall_extension(step.extensions.as_ref())
            .map_err(|err| {
                anyhow!(
                    "trajectory '{}', step {}: invalid Recall step extension: {err}",
                    ctx.trajectory_id,
                    step.step_id
                )
            })?;
        let step_ts =
            parse_opt_ts(step.start_time.as_deref())?.or(parse_opt_ts(step.end_time.as_deref())?);

        let emitted_message_seq = maybe_emit_message(
            ctx.session_uuid,
            step,
            step_ext.as_ref(),
            step_ts,
            &mut used_message_seqs,
            &mut next_message_seq,
            &mut messages,
        );

        if let Some(metrics) = step.metrics.as_ref()
            && step_metrics_has_tokens(metrics)
            && !is_inherited_usage_step(ctx.trajectory_id, step, metrics, ctx.inherited_usage)
        {
            let disjoint =
                InclusiveTokens::from_step_metrics(metrics).to_disjoint().map_err(|err| {
                    anyhow!(
                        "trajectory '{}', step {}: invalid token metrics: {err}",
                        ctx.trajectory_id,
                        step.step_id
                    )
                })?;
            let event_key = next_step_usage_key(
                ctx.trajectory_id,
                step.step_id,
                step_ext.as_ref(),
                metrics,
                &mut used_usage_keys,
            );
            let event = build_usage_event(UsageBuildInput {
                source: ctx.source,
                event_key,
                event_seq: next_usage_seq,
                message_seq: emitted_message_seq,
                timestamp: step_ts.unwrap_or(ctx.started_at),
                step_model: step.model.as_ref(),
                agent_model: ctx.traj.agent.model.as_ref(),
                disjoint,
                token_source: step_ext
                    .as_ref()
                    .and_then(|ext| ext.token_source)
                    .unwrap_or(TokenSource::Observed),
                ext_parser_version: step_ext.as_ref().and_then(|ext| ext.parser_version),
                source_path: ctx.session_ext.and_then(|ext| ext.source_file_path.clone()),
            })?;
            next_usage_seq = next_usage_seq.saturating_add(1);
            usage_events.push(event);
        }

        for action in &step.actions {
            let event = map_action_event(
                &ActionMapInput {
                    trajectory_id: ctx.trajectory_id,
                    step,
                    step_ext: step_ext.as_ref(),
                    action,
                    message_seq: emitted_message_seq,
                    step_ts,
                    source_path: ctx.session_ext.and_then(|ext| ext.source_file_path.as_deref()),
                },
                &mut used_event_seqs,
                &mut next_event_seq,
            )?;
            events.push(event);
        }
    }

    if usage_events.is_empty() && !ctx.inherited_usage.is_full_mode_child {
        let fallback = ctx
            .traj
            .final_metrics
            .as_ref()
            .filter(|fm| final_metrics_has_tokens(fm))
            .map(|fm| ("final_metrics", fm))
            .or_else(|| {
                (ctx.traj_count_for_session == 1)
                    .then(|| {
                        ctx.parent_session
                            .and_then(|s| s.session.final_metrics.as_ref())
                            .filter(|fm| final_metrics_has_tokens(fm))
                            .map(|fm| ("session_final_metrics", fm))
                    })
                    .flatten()
            });

        if let Some((label, final_metrics)) = fallback {
            let disjoint =
                InclusiveTokens::from_final_metrics(final_metrics).to_disjoint().map_err(
                    |err| anyhow!("trajectory '{}': invalid {label}: {err}", ctx.trajectory_id),
                )?;
            let event = build_usage_event(UsageBuildInput {
                source: ctx.source,
                event_key: format!("atif:{}:{label}", ctx.trajectory_id),
                event_seq: 0,
                message_seq: None,
                timestamp: ctx.updated_at.unwrap_or(ctx.started_at),
                step_model: None,
                agent_model: ctx.traj.agent.model.as_ref(),
                disjoint,
                token_source: TokenSource::Derived,
                ext_parser_version: None,
                source_path: ctx.session_ext.and_then(|ext| ext.source_file_path.clone()),
            })?;
            usage_events.push(event);
        }
    }

    Ok((messages, usage_events, events))
}

fn is_inherited_usage_step(
    trajectory_id: &str,
    step: &Step,
    metrics: &StepMetrics,
    filter: &InheritedUsageFilter,
) -> bool {
    if step
        .original_trajectory_id
        .as_deref()
        .is_some_and(|orig| orig != trajectory_id && filter.in_file_trajectories.contains(orig))
    {
        return true;
    }
    if !filter.is_full_mode_child {
        return false;
    }
    if let Some(parent_step_id) = filter.skip_step_id_through {
        return step.step_id <= parent_step_id;
    }
    non_empty(metrics.response_id.as_deref())
        .is_some_and(|resp_id| filter.parent_response_ids.contains(&resp_id))
}

fn maybe_emit_message(
    session_uuid: &str,
    step: &Step,
    step_ext: Option<&RecallStepExt>,
    step_ts: Option<i64>,
    used_seqs: &mut HashSet<u32>,
    next_seq: &mut u32,
    messages: &mut Vec<Message>,
) -> Option<u32> {
    let role = match step.source {
        StepSource::User => Role::User,
        StepSource::Agent => Role::Assistant,
        StepSource::System => return None,
    };
    let text = extract_step_text(&step.content);
    let requested_seq = step_ext.and_then(|ext| ext.message_seq);
    if text.is_empty() && requested_seq.is_none() {
        return None;
    }
    let seq = allocate_seq(requested_seq, used_seqs, next_seq);
    messages.push(Message {
        session_id: session_uuid.to_owned(),
        role,
        content: text,
        timestamp: step_ts,
        seq,
    });
    Some(seq)
}

fn extract_step_text(parts: &[ContentPart]) -> String {
    let mut texts: Vec<&str> = Vec::new();
    for part in parts {
        if let ContentPart::Text { text, .. } = part {
            texts.push(text.as_str());
        }
    }
    match texts.len() {
        0 => String::new(),
        1 => texts[0].to_owned(),
        _ => texts.join("\n"),
    }
}

fn build_usage_event(input: UsageBuildInput<'_>) -> Result<RawUsageEvent> {
    let step_model_name = model_name(input.step_model);
    let agent_model_name = model_name(input.agent_model);
    let model = step_model_name
        .clone()
        .or_else(|| agent_model_name.clone())
        .unwrap_or_else(|| "unknown".to_owned());
    let inherit_agent_provider = step_model_name.is_none() || step_model_name == agent_model_name;
    let provider = input
        .step_model
        .and_then(|m| non_empty(m.provider.as_deref()))
        .or_else(|| {
            inherit_agent_provider
                .then(|| input.agent_model.and_then(|m| non_empty(m.provider.as_deref())))
                .flatten()
        })
        .unwrap_or_else(|| "unknown".to_owned());
    let effort = input
        .step_model
        .and_then(|m| m.reasoning_effort.as_deref())
        .or_else(|| input.agent_model.and_then(|m| m.reasoning_effort.as_deref()))
        .and_then(crate::adapters::usage::normalize_effort);
    let parser_version =
        input.ext_parser_version.unwrap_or(0).max(min_disjoint_parser_version(input.source));

    let event = RawUsageEvent {
        event_key: input.event_key,
        event_seq: input.event_seq,
        message_seq: input.message_seq,
        timestamp: input.timestamp,
        model,
        provider,
        effort,
        input_tokens: i64::try_from(input.disjoint.input_tokens)?,
        output_tokens: i64::try_from(input.disjoint.output_tokens)?,
        cache_read_tokens: i64::try_from(input.disjoint.cache_read_tokens)?,
        cache_write_tokens: i64::try_from(input.disjoint.cache_write_tokens)?,
        reasoning_tokens: i64::try_from(input.disjoint.reasoning_tokens)?,
        token_source: input.token_source,
        parser_version,
        source_path: input.source_path,
        raw_usage_json: None,
    };
    crate::db::usage_store::validate_usage_event(&event)?;
    Ok(event)
}

fn map_action_event(
    input: &ActionMapInput<'_>,
    used_event_seqs: &mut HashSet<u32>,
    next_event_seq: &mut u32,
) -> Result<RawSessionEvent> {
    let action_ext: Option<RecallActionExt> =
        extract_recall_extension(input.action.extensions.as_ref()).map_err(|err| {
            anyhow!(
                "trajectory '{}', step {}, action '{}': invalid Recall action extension: {err}",
                input.trajectory_id,
                input.step.step_id,
                input.action.action_id
            )
        })?;
    let hint = input.action.canonical.as_ref().map(recall_event_hint_from_canonical);
    let event_seq = allocate_seq(
        action_ext.as_ref().and_then(|ext| ext.event_seq),
        used_event_seqs,
        next_event_seq,
    );
    let timestamp = parse_opt_ts(input.action.start_time.as_deref())?
        .or(parse_opt_ts(input.action.end_time.as_deref())?)
        .or(input.step_ts);
    let kind = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.kind.as_deref()))
        .or_else(|| hint.as_ref().map(|h| h.kind.to_owned()))
        .unwrap_or_else(|| "tool_call".to_owned());
    let actor = match input.step.source {
        StepSource::User => "user",
        StepSource::Agent => "assistant",
        StepSource::System => "system",
    }
    .to_owned();
    let status = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.status.as_deref()))
        .or_else(|| derive_action_status(input.action));
    let target = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.target.as_deref()))
        .or_else(|| hint.as_ref().and_then(|h| h.target.clone()))
        .or_else(|| non_empty(input.action.uri.as_deref()));
    let files = match action_ext.as_ref() {
        Some(ext) if !ext.files.is_empty() => ext.files.clone(),
        _ => hint.map_or_default(|h| h.files),
    };
    let summary = action_output_summary(input.action);
    let source_event_id = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.source_event_id.as_deref()))
        .or_else(|| input.action.event_ids.first().cloned());
    let tool_call_id = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.tool_call_id.as_deref()))
        .or_else(|| non_empty(Some(input.action.action_id.as_str())));
    let attrs_json = input.action.arguments.as_ref().map(serde_json::to_string).transpose()?;

    Ok(RawSessionEvent {
        command_evidence_status: action_ext.as_ref().and_then(|ext| ext.command_evidence_status),
        files,
        event_seq,
        timestamp,
        kind,
        actor,
        name: non_empty(Some(input.action.name.as_str())),
        status,
        target,
        message_seq: input.message_seq,
        summary,
        source_path: input.source_path.map(str::to_owned),
        source_event_id,
        tool_call_id,
        is_meta: input.step_ext.and_then(|ext| ext.is_meta),
        visibility: input.step_ext.and_then(|ext| ext.visibility),
        attrs_json,
        parser_version: input.step_ext.and_then(|ext| ext.parser_version).unwrap_or(0),
    })
}

fn derive_action_status(action: &Action) -> Option<String> {
    if action.errored == Some(true) || action.error.is_some() {
        return Some("error".to_owned());
    }
    if let Some(canonical) = action.canonical.as_ref()
        && let CanonicalActionPayload::ShellCommand { shell_command } = &canonical.payload
        && let Some(code) = shell_command.exit_code
    {
        return Some(if code == 0 { "ok" } else { "error" }.to_owned());
    }
    if action.end_time.is_some() || !action.output.is_empty() || action.errored == Some(false) {
        return Some("ok".to_owned());
    }
    None
}

fn action_output_summary(action: &Action) -> Option<String> {
    for part in &action.output {
        if let OutputContentPart::Text { text, .. } = part
            && let Some(trimmed) = non_empty(Some(text.as_str()))
        {
            return Some(trimmed);
        }
    }
    action.error.as_ref().and_then(|err| non_empty(err.message.as_deref()))
}

fn next_step_usage_key(
    trajectory_id: &str,
    step_id: u64,
    step_ext: Option<&RecallStepExt>,
    metrics: &StepMetrics,
    used: &mut HashSet<String>,
) -> String {
    if let Some(ext) = step_ext {
        for key in &ext.usage_event_keys {
            if let Some(trimmed) = non_empty(Some(key.as_str()))
                && used.insert(trimmed.clone())
            {
                return trimmed;
            }
        }
    }
    if let Some(response_id) = non_empty(metrics.response_id.as_deref()) {
        let candidate = format!("atif:{trajectory_id}:step:{step_id}:{response_id}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    let base = format!("atif:{trajectory_id}:step:{step_id}");
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 1_u32;
    loop {
        let candidate = format!("{base}:{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix = suffix.saturating_add(1);
    }
}

fn allocate_seq(preferred: Option<u32>, used: &mut HashSet<u32>, next_seq: &mut u32) -> u32 {
    if let Some(seq) = preferred
        && used.insert(seq)
    {
        *next_seq = (*next_seq).max(seq.saturating_add(1));
        return seq;
    }
    while !used.insert(*next_seq) {
        *next_seq = next_seq.saturating_add(1);
    }
    let assigned = *next_seq;
    *next_seq = next_seq.saturating_add(1);
    assigned
}

fn model_name(model: Option<&ModelMetadata>) -> Option<String> {
    let model = model?;
    non_empty(model.name.as_deref()).or_else(|| non_empty(model.identifier.as_deref()))
}

fn min_disjoint_parser_version(source: &str) -> u32 {
    match source {
        "codex" => 7,
        "gemini-cli" | "qwen-code" | "pi" | "omp" => 2,
        _ => 0,
    }
}

fn step_metrics_has_tokens(metrics: &StepMetrics) -> bool {
    metrics.input_tokens.is_some()
        || metrics.output_tokens.is_some()
        || metrics.cache_read_tokens.is_some()
        || metrics.cache_write_tokens.is_some()
        || metrics.reasoning_tokens.is_some()
}

fn final_metrics_has_tokens(metrics: &FinalMetrics) -> bool {
    metrics.total_input_tokens.is_some()
        || metrics.total_output_tokens.is_some()
        || metrics.total_cache_read_tokens.is_some()
        || metrics.total_cache_write_tokens.is_some()
        || metrics.total_reasoning_tokens.is_some()
}

pub(super) fn parse_opt_ts(raw: Option<&str>) -> Result<Option<i64>> {
    raw.map(parse_rfc3339_ms).transpose().map_err(Into::into)
}

pub(super) fn non_empty(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}
