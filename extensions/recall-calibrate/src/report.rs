use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use serde::Serialize;
use serde_json::Value;

use crate::compact::{self, Call, Compaction, Options, Weights};
use crate::recall::UsageEvent;
use crate::settings::{self, Setting};

const CLAUDE_WINDOW: i64 = 200_000;
const CLAUDE_LONG_WINDOW: i64 = 1_000_000;
const CODEX_WINDOW: i64 = 272_000;

#[derive(Serialize)]
pub struct Report {
    pub time: String,
    pub advice: Vec<Advice>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ContextSummary {
    pub over_128k: ContextOver128k,
    pub buckets: Vec<ContextBucket>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ContextOver128k {
    pub calls: usize,
    pub call_share: f64,
    pub prompt_tokens: i64,
    pub token_share: f64,
    pub cache_read_tokens: i64,
    pub cache_read_share: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ContextBucket {
    pub range: &'static str,
    pub calls: usize,
    pub call_share: f64,
    pub prompt_tokens: i64,
    pub token_share: f64,
    pub cache_read_tokens: i64,
    pub cache_read_share: f64,
    pub cache_read_per_write: Option<f64>,
    pub cache_read_per_input: Option<f64>,
}

#[derive(Serialize)]
pub struct Advice {
    pub agent: &'static str,
    pub model: String,
    pub calls: usize,
    pub setting: Setting,
    pub apply: Option<i64>,
    pub saving: Option<f64>,
    pub skipped: Option<String>,
    pub compaction: Option<Compaction>,
    pub context: ContextSummary,
}

#[derive(Clone, Copy)]
struct BucketSpec {
    range: &'static str,
    min: i64,
    max: Option<i64>,
}

const CLAUDE_BUCKETS: [BucketSpec; 4] = [
    BucketSpec { range: "<64K", min: 0, max: Some(63_999) },
    BucketSpec { range: "64-128K", min: 64_000, max: Some(128_000) },
    BucketSpec { range: "128-200K", min: 128_001, max: Some(200_000) },
    BucketSpec { range: ">200K", min: 200_001, max: None },
];

const CODEX_BUCKETS: [BucketSpec; 5] = [
    BucketSpec { range: "<64K", min: 0, max: Some(63_999) },
    BucketSpec { range: "64-128K", min: 64_000, max: Some(128_000) },
    BucketSpec { range: "128-200K", min: 128_001, max: Some(200_000) },
    BucketSpec { range: "200-272K", min: 200_001, max: Some(272_000) },
    BucketSpec { range: ">272K", min: 272_001, max: None },
];

struct ContextSample {
    prompt: i64,
    input: i64,
    cache_read: i64,
    cache_write: i64,
}

#[derive(Default)]
struct BucketAccum {
    calls: usize,
    prompt_tokens: i64,
    input_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
}

fn to_context_sample(event: &UsageEvent) -> Option<ContextSample> {
    let input = event.input_tokens.max(0);
    let cache_read = event.cache_read_tokens.max(0);
    let cache_write = event.cache_write_tokens.max(0);
    let prompt = input + cache_read + cache_write;
    (prompt > 0).then_some(ContextSample { prompt, input, cache_read, cache_write })
}

fn share_usize(part: usize, total: usize) -> f64 {
    if total > 0 { part as f64 / total as f64 } else { 0.0 }
}

fn share_i64(part: i64, total: i64) -> f64 {
    if total > 0 { part as f64 / total as f64 } else { 0.0 }
}

fn ratio_i64(numerator: i64, denominator: i64) -> Option<f64> {
    (denominator > 0).then(|| numerator as f64 / denominator as f64)
}

fn summarize_context(agent: &'static str, samples: &[ContextSample]) -> ContextSummary {
    let specs: &[BucketSpec] = match agent {
        "claude-code" => &CLAUDE_BUCKETS,
        _ => &CODEX_BUCKETS,
    };
    let mut total_calls = 0usize;
    let mut total_prompt = 0i64;
    let mut total_cache_read = 0i64;
    let mut over_calls = 0usize;
    let mut over_prompt = 0i64;
    let mut over_cache_read = 0i64;
    let mut accums: Vec<BucketAccum> = specs.iter().map(|_| BucketAccum::default()).collect();

    for sample in samples {
        total_calls += 1;
        total_prompt = total_prompt.saturating_add(sample.prompt);
        total_cache_read = total_cache_read.saturating_add(sample.cache_read);
        if sample.prompt > 128_000 {
            over_calls += 1;
            over_prompt = over_prompt.saturating_add(sample.prompt);
            over_cache_read = over_cache_read.saturating_add(sample.cache_read);
        }
        for (idx, spec) in specs.iter().enumerate() {
            if sample.prompt >= spec.min && spec.max.is_none_or(|max| sample.prompt <= max) {
                let acc = &mut accums[idx];
                acc.calls += 1;
                acc.prompt_tokens = acc.prompt_tokens.saturating_add(sample.prompt);
                acc.input_tokens = acc.input_tokens.saturating_add(sample.input);
                acc.cache_read_tokens = acc.cache_read_tokens.saturating_add(sample.cache_read);
                acc.cache_write_tokens = acc.cache_write_tokens.saturating_add(sample.cache_write);
                break;
            }
        }
    }

    let buckets = specs
        .iter()
        .zip(accums)
        .map(|(spec, acc)| ContextBucket {
            range: spec.range,
            calls: acc.calls,
            call_share: share_usize(acc.calls, total_calls),
            prompt_tokens: acc.prompt_tokens,
            token_share: share_i64(acc.prompt_tokens, total_prompt),
            cache_read_tokens: acc.cache_read_tokens,
            cache_read_share: share_i64(acc.cache_read_tokens, total_cache_read),
            cache_read_per_write: ratio_i64(acc.cache_read_tokens, acc.cache_write_tokens),
            cache_read_per_input: ratio_i64(acc.cache_read_tokens, acc.input_tokens),
        })
        .collect();

    ContextSummary {
        over_128k: ContextOver128k {
            calls: over_calls,
            call_share: share_usize(over_calls, total_calls),
            prompt_tokens: over_prompt,
            token_share: share_i64(over_prompt, total_prompt),
            cache_read_tokens: over_cache_read,
            cache_read_share: share_i64(over_cache_read, total_cache_read),
        },
        buckets,
    }
}

fn to_call(event: &UsageEvent) -> Option<Call> {
    let prompt = event.input_tokens + event.cache_read_tokens + event.cache_write_tokens;
    if prompt <= 0 {
        return None;
    }
    let stream = event
        .source_path
        .clone()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| event.session_id.clone());
    let wrote1 = raw(event)
        .and_then(|v| {
            v.pointer("/cache_creation/ephemeral_1h_input_tokens").and_then(Value::as_i64)
        })
        .unwrap_or(0);
    Some(Call {
        time: event.timestamp,
        stream,
        prompt,
        out: event.output_tokens + event.reasoning_tokens,
        wrote: event.cache_write_tokens,
        wrote1,
    })
}

fn raw(event: &UsageEvent) -> Option<Value> {
    serde_json::from_str(event.raw_usage_json.as_deref()?).ok()
}

fn advice(
    agent: &'static str,
    model: String,
    calls: &[Call],
    samples: &[ContextSample],
    setting: Setting,
    weights: Weights,
    options: Options,
) -> Advice {
    let compaction = compact::advise(calls, weights, options);
    let skipped = compaction.is_none().then(|| {
        if (calls.len() as i64) < compact::MIN_CALLS {
            format!("needs at least {} calls with a usable prompt", compact::MIN_CALLS)
        } else {
            "no candidate window fits between the post-compaction floor and the model window"
                .to_string()
        }
    });
    let apply = compaction
        .as_ref()
        .filter(|c| c.best != c.current || setting.value.is_some_and(|v| v != c.best))
        .map(|c| c.best);
    let saving =
        compaction.as_ref().map(|c| if c.cost > 0.0 { (c.cost - c.low) / c.cost } else { 0.0 });
    let context = summarize_context(agent, samples);
    Advice {
        agent,
        model,
        calls: calls.len(),
        setting,
        apply,
        saving,
        skipped,
        compaction,
        context,
    }
}

pub fn claude(events: &[UsageEvent]) -> Vec<Advice> {
    let mut by_model: BTreeMap<String, (Vec<Call>, Vec<ContextSample>)> = BTreeMap::new();
    for event in events {
        let model = event.model.as_deref().unwrap_or("").to_lowercase();
        let Some(key) = settings::claude_model_key(&model) else { continue };
        if let (Some(call), Some(sample)) = (to_call(event), to_context_sample(event)) {
            let entry = by_model.entry(key).or_default();
            entry.0.push(call);
            entry.1.push(sample);
        }
    }
    let mut out: Vec<Advice> = by_model
        .into_iter()
        .map(|(model, (calls, samples))| {
            let setting = settings::claude(&model);
            let window = if calls.iter().any(|c| c.prompt > CLAUDE_WINDOW) {
                CLAUDE_LONG_WINDOW
            } else {
                CLAUDE_WINDOW
            };
            let options = Options {
                min: 100_000,
                max: 1_000_000,
                reserve: 33_000,
                current: setting.value.unwrap_or(0),
                window,
            };
            advice(
                "claude-code",
                model.clone(),
                &calls,
                &samples,
                setting,
                Weights::for_model(&model),
                options,
            )
        })
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.calls));
    out
}

pub fn codex(events: &[UsageEvent]) -> Vec<Advice> {
    let mut models = BTreeSet::new();
    let mut calls = vec![];
    let mut samples = vec![];
    let mut window = 0;
    for event in events {
        let Some(call) = to_call(event) else { continue };
        let Some(sample) = to_context_sample(event) else { continue };
        let context = raw(event)
            .and_then(|v| v.get("model_context_window").and_then(Value::as_i64))
            .filter(|w| *w > 0)
            .unwrap_or(CODEX_WINDOW);
        window = window.max(context).max(call.prompt);
        if let Some(model) = event.model.as_deref().filter(|m| !m.is_empty()) {
            models.insert(model.to_lowercase());
        }
        calls.push(call);
        samples.push(sample);
    }
    if calls.is_empty() {
        return vec![];
    }
    let setting = settings::codex();
    let current = setting.value.unwrap_or(0);
    let options = Options {
        min: 50_000,
        max: 1_000_000.max(window).max(current),
        reserve: 0,
        current,
        window,
    };
    let model = models.into_iter().collect::<Vec<_>>().join(",");
    let weights = Weights::for_model(&model);
    vec![advice("codex", model, &calls, &samples, setting, weights, options)]
}

fn k(tokens: i64) -> String {
    format!("{}K", (tokens + 500) / 1000)
}

pub fn render_text(report: &Report) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Compaction window advice over {}", report.time);
    if report.advice.is_empty() {
        let _ = writeln!(out, "\nNo Claude Code or Codex usage found.");
    }
    for a in &report.advice {
        let _ = writeln!(out, "\n{} {} ({} calls)", a.agent, a.model, a.calls);
        let now = match a.setting.value {
            Some(v) => format!("{} from {}", k(v), a.setting.source),
            None => "not set".to_string(),
        };
        let _ = writeln!(out, "  setting  {} in {} ({})", a.setting.key, a.setting.file, now);
        if let Some(lock) = &a.setting.locked_by {
            let _ = writeln!(out, "  locked   environment variable {lock} overrides the file");
        }
        if let Some(c) = &a.compaction {
            let saving = a.saving.unwrap_or(0.0) * 100.0;
            if c.best == c.current {
                let _ =
                    writeln!(out, "  advice   keep {} (no window saves 3% or more)", k(c.current));
            } else {
                let _ = writeln!(
                    out,
                    "  advice   {} -> {}, {:.1}% fewer weighted tokens, compactions {} -> {}",
                    k(c.current),
                    k(c.best),
                    saving,
                    c.compacts_current,
                    c.compacts_best
                );
            }
            let f = &c.facts;
            let _ = writeln!(
                out,
                "  observed {} conversations, {} compactions (median {} -> {}), median growth {}/call",
                f.streams,
                f.compacts,
                k(f.peak),
                k(f.after),
                k(f.growth)
            );
        } else {
            let _ = writeln!(out, "  skipped  {}", a.skipped.as_deref().unwrap_or(""));
        }
        render_context_text(&mut out, a.agent, &a.context);
    }
    out
}

fn render_context_text(out: &mut String, agent: &str, context: &ContextSummary) {
    let over = &context.over_128k;
    let _ = writeln!(
        out,
        "  context  >128K: {:.1}% of calls, {:.1}% of prompt tokens, {:.1}% of cache reads",
        over.call_share * 100.0,
        over.token_share * 100.0,
        over.cache_read_share * 100.0
    );
    for bucket in &context.buckets {
        let (ratio_label, ratio_value) = if agent == "claude-code" {
            ("read/write", bucket.cache_read_per_write)
        } else {
            ("read/input", bucket.cache_read_per_input)
        };
        let ratio = match ratio_value {
            Some(v) => format!("{v:.1}x"),
            None => "n/a".to_string(),
        };
        let _ = writeln!(
            out,
            "           {:<8} {:5.1}% calls {:5.1}% tokens {:5.1}% cache read   {} {}",
            bucket.range,
            bucket.call_share * 100.0,
            bucket.token_share * 100.0,
            bucket.cache_read_share * 100.0,
            ratio_label,
            ratio
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(
        model: &str,
        input_tokens: i64,
        cache_read_tokens: i64,
        cache_write_tokens: i64,
    ) -> UsageEvent {
        let mut ev: UsageEvent = serde_json::from_value(serde_json::json!({
            "is_counted": true,
            "timestamp": 1_760_000_000_000_i64,
            "model": model,
            "input_tokens": input_tokens,
            "output_tokens": 100,
            "reasoning_tokens": 0,
            "cache_read_tokens": cache_read_tokens,
            "cache_write_tokens": cache_write_tokens
        }))
        .unwrap();
        ev.session_id = "s1".to_string();
        ev
    }

    #[test]
    fn context_buckets_and_text_render_cover_claude_and_codex_even_when_skipped() {
        let claude_events = vec![
            event("claude-opus-4-6", 100, 40_000, 4_000),
            event("claude-opus-4-6", 200, 140_000, 10_000),
            event("claude-opus-4-6", 300, 210_000, 5_000),
        ];
        let claude_advice = claude(&claude_events);
        assert_eq!(claude_advice.len(), 1);
        assert!(claude_advice[0].compaction.is_none());
        let ctx = &claude_advice[0].context;
        assert_eq!(ctx.over_128k.calls, 2);
        assert_eq!(ctx.over_128k.prompt_tokens, 365_500);
        assert_eq!(ctx.over_128k.cache_read_tokens, 350_000);
        assert_eq!(ctx.buckets.len(), 4);
        assert_eq!(ctx.buckets[0].range, "<64K");
        assert_eq!(ctx.buckets[0].calls, 1);
        assert_eq!(ctx.buckets[0].cache_read_per_write, Some(10.0));
        assert_eq!(ctx.buckets[2].range, "128-200K");
        assert_eq!(ctx.buckets[2].calls, 1);
        assert_eq!(ctx.buckets[3].range, ">200K");
        assert_eq!(ctx.buckets[3].calls, 1);

        let codex_events = vec![
            event("gpt-5.4", 1_000, 40_000, 0),
            event("gpt-5.4", 2_000, 150_000, 0),
            event("gpt-5.4", 3_000, 250_000, 0),
        ];
        let codex_advice = codex(&codex_events);
        assert_eq!(codex_advice.len(), 1);
        let codex_ctx = &codex_advice[0].context;
        assert_eq!(codex_ctx.over_128k.calls, 2);
        assert_eq!(codex_ctx.buckets.len(), 5);
        assert_eq!(codex_ctx.buckets[0].cache_read_per_write, None);
        assert_eq!(codex_ctx.buckets[0].cache_read_per_input, Some(40.0));
        assert_eq!(codex_ctx.buckets[3].range, "200-272K");
        assert_eq!(codex_ctx.buckets[3].calls, 1);

        let claude_text = render_text(&Report { time: "7d".to_string(), advice: claude_advice });
        assert!(claude_text.contains("skipped"));
        assert!(claude_text.contains("context  >128K:"));
        assert!(claude_text.contains("read/write 10.0x"));

        let codex_text = render_text(&Report { time: "7d".to_string(), advice: codex_advice });
        assert!(codex_text.contains("200-272K"));
        assert!(codex_text.contains("read/input 40.0x"));
    }
}
