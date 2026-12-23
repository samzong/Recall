use std::fmt;

use super::types::{FinalMetrics, GranularTokenUsage, StepMetrics};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DisjointTokens {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cache_read_tokens: u64,
    pub(crate) cache_write_tokens: u64,
    pub(crate) reasoning_tokens: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct InclusiveTokens {
    pub(crate) input_tokens: Option<u64>,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) cache_read_tokens: Option<u64>,
    pub(crate) cache_write_tokens: Option<u64>,
    pub(crate) reasoning_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TokenConversionError {
    NegativeTokenCount { field: &'static str, value: i64 },
    Overflow { field: &'static str },
    MissingInputForCache { cache_read_tokens: u64, cache_write_tokens: u64 },
    InputLessThanCache { input_tokens: u64, cache_read_tokens: u64, cache_write_tokens: u64 },
    MissingOutputForReasoning { reasoning_tokens: u64 },
    OutputLessThanReasoning { output_tokens: u64, reasoning_tokens: u64 },
}

impl fmt::Display for TokenConversionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NegativeTokenCount { field, value } => {
                write!(f, "token count '{field}' must be non-negative, got {value}")
            }
            Self::Overflow { field } => {
                write!(f, "token arithmetic overflow while computing '{field}'")
            }
            Self::MissingInputForCache { cache_read_tokens, cache_write_tokens } => {
                write!(
                    f,
                    "cache tokens (read={cache_read_tokens}, write={cache_write_tokens}) require input_tokens"
                )
            }
            Self::InputLessThanCache { input_tokens, cache_read_tokens, cache_write_tokens } => {
                write!(
                    f,
                    "input_tokens ({input_tokens}) is smaller than cache_read_tokens ({cache_read_tokens}) + cache_write_tokens ({cache_write_tokens})"
                )
            }
            Self::MissingOutputForReasoning { reasoning_tokens } => {
                write!(f, "reasoning_tokens ({reasoning_tokens}) requires output_tokens")
            }
            Self::OutputLessThanReasoning { output_tokens, reasoning_tokens } => {
                write!(
                    f,
                    "output_tokens ({output_tokens}) is smaller than reasoning_tokens ({reasoning_tokens})"
                )
            }
        }
    }
}

impl std::error::Error for TokenConversionError {}

impl DisjointTokens {
    pub(crate) fn from_signed(
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
        cache_write_tokens: i64,
        reasoning_tokens: i64,
    ) -> Result<Self, TokenConversionError> {
        Ok(Self {
            input_tokens: non_negative_u64("input_tokens", input_tokens)?,
            output_tokens: non_negative_u64("output_tokens", output_tokens)?,
            cache_read_tokens: non_negative_u64("cache_read_tokens", cache_read_tokens)?,
            cache_write_tokens: non_negative_u64("cache_write_tokens", cache_write_tokens)?,
            reasoning_tokens: non_negative_u64("reasoning_tokens", reasoning_tokens)?,
        })
    }

    pub(crate) fn total_tokens(self) -> Result<u64, TokenConversionError> {
        self.input_tokens
            .checked_add(self.output_tokens)
            .and_then(|sum| sum.checked_add(self.cache_read_tokens))
            .and_then(|sum| sum.checked_add(self.cache_write_tokens))
            .and_then(|sum| sum.checked_add(self.reasoning_tokens))
            .ok_or(TokenConversionError::Overflow { field: "total_tokens" })
    }

    pub(crate) fn to_inclusive(self) -> Result<InclusiveTokens, TokenConversionError> {
        disjoint_to_inclusive(self)
    }

    pub(crate) fn to_step_metrics(self) -> Result<StepMetrics, TokenConversionError> {
        let inclusive = self.to_inclusive()?;
        Ok(StepMetrics {
            input_tokens: inclusive.input_tokens,
            output_tokens: inclusive.output_tokens,
            cache_read_tokens: inclusive.cache_read_tokens,
            cache_write_tokens: inclusive.cache_write_tokens,
            reasoning_tokens: inclusive.reasoning_tokens,
            ..StepMetrics::default()
        })
    }

    pub(crate) fn to_final_metrics(
        self,
        total_steps: Option<u64>,
        total_llm_calls: Option<u64>,
        total_duration_ms: Option<f64>,
    ) -> Result<FinalMetrics, TokenConversionError> {
        let inclusive = self.to_inclusive()?;
        Ok(FinalMetrics {
            total_input_tokens: inclusive.input_tokens,
            total_output_tokens: inclusive.output_tokens,
            total_cache_read_tokens: inclusive.cache_read_tokens,
            total_cache_write_tokens: inclusive.cache_write_tokens,
            total_reasoning_tokens: inclusive.reasoning_tokens,
            total_steps,
            total_llm_calls,
            total_duration_ms,
            ..FinalMetrics::default()
        })
    }
}

impl InclusiveTokens {
    pub(crate) fn from_step_metrics(metrics: &StepMetrics) -> Self {
        Self {
            input_tokens: metrics.input_tokens,
            output_tokens: metrics.output_tokens,
            cache_read_tokens: metrics.cache_read_tokens,
            cache_write_tokens: metrics.cache_write_tokens,
            reasoning_tokens: metrics.reasoning_tokens,
        }
    }

    pub(crate) fn from_final_metrics(metrics: &FinalMetrics) -> Self {
        Self {
            input_tokens: metrics.total_input_tokens,
            output_tokens: metrics.total_output_tokens,
            cache_read_tokens: metrics.total_cache_read_tokens,
            cache_write_tokens: metrics.total_cache_write_tokens,
            reasoning_tokens: metrics.total_reasoning_tokens,
        }
    }

    pub(crate) fn from_granular(usage: &GranularTokenUsage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            reasoning_tokens: usage.reasoning_tokens,
        }
    }

    pub(crate) fn validate(self) -> Result<(), TokenConversionError> {
        let _ = self.to_disjoint()?;
        Ok(())
    }

    pub(crate) fn to_disjoint(self) -> Result<DisjointTokens, TokenConversionError> {
        inclusive_to_disjoint(self)
    }
}

pub(crate) fn disjoint_to_inclusive(
    tokens: DisjointTokens,
) -> Result<InclusiveTokens, TokenConversionError> {
    let cache_sum = tokens
        .cache_read_tokens
        .checked_add(tokens.cache_write_tokens)
        .ok_or(TokenConversionError::Overflow { field: "cache_tokens" })?;
    let inclusive_input = tokens
        .input_tokens
        .checked_add(cache_sum)
        .ok_or(TokenConversionError::Overflow { field: "input_tokens" })?;
    let inclusive_output = tokens
        .output_tokens
        .checked_add(tokens.reasoning_tokens)
        .ok_or(TokenConversionError::Overflow { field: "output_tokens" })?;
    Ok(InclusiveTokens {
        input_tokens: Some(inclusive_input),
        output_tokens: Some(inclusive_output),
        cache_read_tokens: (tokens.cache_read_tokens > 0).then_some(tokens.cache_read_tokens),
        cache_write_tokens: (tokens.cache_write_tokens > 0).then_some(tokens.cache_write_tokens),
        reasoning_tokens: (tokens.reasoning_tokens > 0).then_some(tokens.reasoning_tokens),
    })
}

pub(crate) fn inclusive_to_disjoint(
    tokens: InclusiveTokens,
) -> Result<DisjointTokens, TokenConversionError> {
    let cache_read = tokens.cache_read_tokens.unwrap_or(0);
    let cache_write = tokens.cache_write_tokens.unwrap_or(0);
    let has_cache = tokens.cache_read_tokens.is_some() || tokens.cache_write_tokens.is_some();
    let cache_sum = cache_read
        .checked_add(cache_write)
        .ok_or(TokenConversionError::Overflow { field: "cache_tokens" })?;

    let disjoint_input = match tokens.input_tokens {
        Some(input) => {
            input.checked_sub(cache_sum).ok_or(TokenConversionError::InputLessThanCache {
                input_tokens: input,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
            })?
        }
        None if has_cache => {
            return Err(TokenConversionError::MissingInputForCache {
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
            });
        }
        None => 0,
    };

    let reasoning = tokens.reasoning_tokens.unwrap_or(0);
    let disjoint_output = match tokens.output_tokens {
        Some(output) => {
            output.checked_sub(reasoning).ok_or(TokenConversionError::OutputLessThanReasoning {
                output_tokens: output,
                reasoning_tokens: reasoning,
            })?
        }
        None if tokens.reasoning_tokens.is_some() => {
            return Err(TokenConversionError::MissingOutputForReasoning {
                reasoning_tokens: reasoning,
            });
        }
        None => 0,
    };

    Ok(DisjointTokens {
        input_tokens: disjoint_input,
        output_tokens: disjoint_output,
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        reasoning_tokens: reasoning,
    })
}

fn non_negative_u64(field: &'static str, value: i64) -> Result<u64, TokenConversionError> {
    u64::try_from(value).map_err(|_| TokenConversionError::NegativeTokenCount { field, value })
}
