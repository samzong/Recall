use anyhow::Result;

use crate::atif::{DisjointTokens, ModelMetadata, StepMetrics};
use crate::types::SessionUsageEventRecord;

#[derive(Default)]
pub(super) struct StepUsageAggregate {
    pub(super) metrics: Option<StepMetrics>,
    pub(super) model: Option<ModelMetadata>,
    pub(super) keys: Vec<String>,
    pub(super) token_source: Option<crate::types::TokenSource>,
    pub(super) parser_version: Option<u32>,
}

pub(super) fn aggregate_step_usage(
    usage_events: &[SessionUsageEventRecord],
) -> Result<StepUsageAggregate> {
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

pub(super) fn add_disjoint(left: DisjointTokens, right: DisjointTokens) -> Result<DisjointTokens> {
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

pub(super) fn model_from_usage(usage: &SessionUsageEventRecord) -> Option<ModelMetadata> {
    let name = (!usage.model.is_empty()).then(|| usage.model.clone());
    let provider = (!usage.provider.is_empty()).then(|| usage.provider.clone());
    let reasoning_effort = usage.effort.clone().filter(|effort| !effort.is_empty());
    if name.is_none() && provider.is_none() && reasoning_effort.is_none() {
        return None;
    }
    Some(ModelMetadata { name, provider, reasoning_effort, ..ModelMetadata::default() })
}
