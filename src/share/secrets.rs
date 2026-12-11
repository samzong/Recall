use std::collections::BTreeMap;

use anyhow::{Result, bail};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};

use crate::types::{EvidenceVisibility, Message, Session, SessionEventRecord};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SecretWarning {
    pub(crate) session_id: String,
    pub(crate) rule_id: &'static str,
    pub(crate) count: usize,
}

pub(crate) fn scan_session(
    session: &Session,
    messages: &[Message],
    events: &[SessionEventRecord],
    tldr: Option<&str>,
) -> Vec<SecretWarning> {
    let mut counts = BTreeMap::new();
    for text in std::iter::once(session.title.as_str())
        .chain(session.custom_title.as_deref())
        .chain(session.summary.as_deref())
        .chain(messages.iter().map(|message| message.content.as_str()))
        .chain(
            events
                .iter()
                .filter(|event| {
                    event.is_meta != Some(true)
                        && !matches!(
                            event.visibility,
                            Some(EvidenceVisibility::Hidden | EvidenceVisibility::Inactive)
                        )
                })
                .flat_map(|event| {
                    [
                        event.name.as_deref(),
                        event.status.as_deref(),
                        event.target.as_deref(),
                        event.summary.as_deref(),
                    ]
                    .into_iter()
                    .flatten()
                }),
        )
        .chain(tldr)
    {
        scan_text(text, &mut counts);
    }
    counts
        .into_iter()
        .map(|(rule_id, count)| SecretWarning { session_id: session.id.clone(), rule_id, count })
        .collect()
}

pub(crate) fn diagnostic_title(title: &str) -> String {
    let mut counts = BTreeMap::new();
    scan_text(title, &mut counts);
    if counts.is_empty() { title.to_string() } else { "[credentials withheld]".to_string() }
}

pub(crate) fn scan_output(session_id: &str, text: &str) -> Vec<SecretWarning> {
    let mut counts = BTreeMap::new();
    scan_text(text, &mut counts);
    counts
        .into_iter()
        .map(|(rule_id, count)| SecretWarning {
            session_id: session_id.to_string(),
            rule_id,
            count,
        })
        .collect()
}

pub(super) fn scan_rendered_output(session_id: &str, html: &str) -> Vec<SecretWarning> {
    let mut counts = BTreeMap::new();
    let decoded = decode_entities(html);
    scan_literal(decoded.as_deref().unwrap_or(html), &mut counts);
    if let Some(stripped) = strip_inline_html_tags(html) {
        let stripped_decoded = decode_entities(&stripped);
        merge_max(&mut counts, stripped_decoded.as_deref().unwrap_or(&stripped));
    }
    counts
        .into_iter()
        .map(|(rule_id, count)| SecretWarning {
            session_id: session_id.to_string(),
            rule_id,
            count,
        })
        .collect()
}

pub(crate) fn scan_json_output(session_id: &str, value: &serde_json::Value) -> Vec<SecretWarning> {
    let mut counts = BTreeMap::new();
    scan_json_value(value, &mut counts);
    counts
        .into_iter()
        .map(|(rule_id, count)| SecretWarning {
            session_id: session_id.to_string(),
            rule_id,
            count,
        })
        .collect()
}

fn scan_json_value(value: &serde_json::Value, counts: &mut BTreeMap<&'static str, usize>) {
    match value {
        serde_json::Value::String(text) => scan_json_string(text, counts),
        serde_json::Value::Array(values) => {
            for value in values {
                scan_json_value(value, counts);
            }
        }
        serde_json::Value::Object(values) => {
            for (key, value) in values {
                scan_json_string(key, counts);
                scan_json_value(value, counts);
            }
        }
        _ => {}
    }
}

struct JsonStrings(Vec<String>);

impl<'de> Deserialize<'de> for JsonStrings {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = JsonStrings;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON value")
            }

            fn visit_str<E: serde::de::Error>(
                self,
                value: &str,
            ) -> std::result::Result<Self::Value, E> {
                Ok(JsonStrings(vec![value.to_string()]))
            }

            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(JsonStrings(Vec::new()))
            }

            fn visit_bool<E: serde::de::Error>(
                self,
                _: bool,
            ) -> std::result::Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_i64<E: serde::de::Error>(self, _: i64) -> std::result::Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_u64<E: serde::de::Error>(self, _: u64) -> std::result::Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_f64<E: serde::de::Error>(self, _: f64) -> std::result::Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut strings = Vec::new();
                while let Some(JsonStrings(values)) = sequence.next_element()? {
                    strings.extend(values);
                }
                Ok(JsonStrings(strings))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut strings = Vec::new();
                while let Some((key, JsonStrings(values))) =
                    map.next_entry::<String, JsonStrings>()?
                {
                    strings.push(key);
                    strings.extend(values);
                }
                Ok(JsonStrings(strings))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

fn scan_json_string(text: &str, counts: &mut BTreeMap<&'static str, usize>) {
    if let Ok(JsonStrings(strings)) = serde_json::from_str(text) {
        for value in strings {
            scan_json_string(&value, counts);
        }
    } else {
        scan_text(text, counts);
    }
}

pub(crate) fn refuse(warnings: &[SecretWarning], override_flag: Option<&str>) -> Result<()> {
    if warnings.is_empty() {
        return Ok(());
    }
    let details = serde_json::to_string(warnings)?;
    if let Some(flag) = override_flag {
        bail!(
            "credential scan refused output: {details}. Review the selected content before using {flag} to allow secrets"
        );
    }
    bail!(
        "credential scan refused output: {details}. Remove credentials or omit --reject-secrets to export raw content"
    );
}

fn merge_max(target: &mut BTreeMap<&'static str, usize>, candidate: &str) {
    let mut candidate_counts = BTreeMap::new();
    scan_literal(candidate, &mut candidate_counts);
    for (rule, count) in candidate_counts {
        let entry = target.entry(rule).or_default();
        *entry = (*entry).max(count);
    }
}

fn scan_text(text: &str, counts: &mut BTreeMap<&'static str, usize>) {
    let mut raw_counts = BTreeMap::new();
    scan_literal(text, &mut raw_counts);
    if let Some(decoded) = decode_entities(text) {
        merge_max(&mut raw_counts, &decoded);
    }
    if let Some(visible) = markdown_visible_text(text) {
        merge_max(&mut raw_counts, &visible);
    }
    for (rule, count) in raw_counts {
        *counts.entry(rule).or_default() += count;
    }
}

fn markdown_visible_text(text: &str) -> Option<String> {
    if !text.contains(['*', '_', '~', '`', '[', '\\', '&']) {
        return None;
    }
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut visible = String::with_capacity(text.len());
    let mut extra_targets = Vec::new();
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(
                Tag::Link { dest_url, title, .. } | Tag::Image { dest_url, title, .. },
            ) => {
                if !dest_url.is_empty() {
                    extra_targets.push(dest_url.into_string());
                }
                if !title.is_empty() {
                    extra_targets.push(title.into_string());
                }
            }
            Event::Text(value)
            | Event::Code(value)
            | Event::Html(value)
            | Event::InlineHtml(value) => visible.push_str(&value),
            Event::SoftBreak
            | Event::HardBreak
            | Event::Rule
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::BlockQuote(_)
                | TagEnd::CodeBlock
                | TagEnd::Item
                | TagEnd::TableCell
                | TagEnd::TableRow
                | TagEnd::TableHead,
            ) => visible.push('\n'),
            _ => {}
        }
    }
    for target in extra_targets {
        visible.push('\n');
        visible.push_str(&target);
    }
    (visible != text).then_some(visible)
}

fn strip_inline_html_tags(html: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let mut stripped = String::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        let mut cursor = index + 1;
        if cursor < bytes.len() && bytes[cursor] == b'/' {
            cursor += 1;
        }
        let name_start = cursor;
        while cursor < bytes.len() && bytes[cursor].is_ascii_alphabetic() {
            cursor += 1;
        }
        let tag_name = &html[name_start..cursor];
        let is_inline = ["em", "strong", "del", "code", "a"]
            .iter()
            .any(|name| tag_name.eq_ignore_ascii_case(name));
        let valid_boundary = cursor < bytes.len()
            && (bytes[cursor] == b'>'
                || bytes[cursor] == b'/'
                || bytes[cursor].is_ascii_whitespace());
        if is_inline
            && valid_boundary
            && let Some(rel_end) = html[cursor..].find('>')
        {
            stripped.push_str(&html[start..index]);
            index = cursor + rel_end + 1;
            start = index;
            continue;
        }
        index += 1;
    }
    if start == 0 {
        return None;
    }
    stripped.push_str(&html[start..]);
    Some(stripped)
}

fn decode_entities(text: &str) -> Option<String> {
    let mut decoded = String::new();
    let mut start = 0;
    for (offset, _) in text.match_indices('&') {
        if offset < start {
            continue;
        }
        let candidate = &text[offset..];
        let Some(end) = candidate.bytes().take(33).position(|byte| byte == b';') else {
            continue;
        };
        let entity = &candidate[..=end];
        let mut parser = Parser::new(entity);
        let Some(Event::Start(Tag::Paragraph)) = parser.next() else { continue };
        let Some(Event::Text(value)) = parser.next() else { continue };
        if value.as_ref() == entity
            || !matches!(parser.next(), Some(Event::End(TagEnd::Paragraph)))
            || parser.next().is_some()
        {
            continue;
        }
        decoded.push_str(&text[start..offset]);
        decoded.push_str(&value);
        start = offset + entity.len();
    }
    if start == 0 {
        return None;
    }
    decoded.push_str(&text[start..]);
    Some(decoded)
}

struct SecretSpan {
    start: usize,
    end: usize,
    rule: &'static str,
}

mod redact;
pub(crate) use redact::redact_text;
use redact::truncated_pem_end;

fn scan_literal(text: &str, counts: &mut BTreeMap<&'static str, usize>) {
    for span in literal_spans(text) {
        *counts.entry(span.rule).or_default() += 1;
    }
}

fn literal_spans(text: &str) -> Vec<SecretSpan> {
    let mut spans = Vec::new();
    for (prefix, rule, minimum, exact, alphabet) in [
        ("ghp_", "github_token", 36, false, 0),
        ("github_pat_", "github_token", 22, false, 1),
        ("gho_", "github_token", 36, false, 0),
        ("ghs_", "github_token", 36, false, 0),
        ("ghu_", "github_token", 36, false, 0),
        ("sk-ant-api03-", "anthropic_api_key", 20, false, 2),
        ("sk-proj-", "openai_api_key", 20, false, 2),
        ("sk-svcacct-", "openai_api_key", 20, false, 2),
        ("sk-", "openai_api_key", 48, true, 0),
        ("AKIA", "aws_access_key_id", 16, true, 3),
        ("ASIA", "aws_access_key_id", 16, true, 3),
        ("AIza", "google_api_key", 35, true, 2),
        ("xoxb-", "slack_token", 10, false, 2),
        ("xoxa-", "slack_token", 10, false, 2),
        ("xoxp-", "slack_token", 10, false, 2),
        ("xoxr-", "slack_token", 10, false, 2),
        ("xoxs-", "slack_token", 10, false, 2),
        ("sk_live_", "stripe_live_key", 16, false, 0),
        ("rk_live_", "stripe_live_key", 16, false, 0),
        ("hf_", "huggingface_token", 30, false, 0),
        ("lin_api_", "linear_api_key", 32, false, 0),
        ("npm_", "npm_access_token", 36, false, 0),
        ("pypi-AgEIcHlwaS5vcmc", "pypi_upload_token", 16, false, 2),
    ] {
        for (offset, _) in text.match_indices(prefix) {
            let before = &text[..offset];
            if before.bytes().next_back().is_some_and(token_char) && !escaped_boundary(before) {
                continue;
            }
            let suffix = &text.as_bytes()[offset + prefix.len()..];
            let length = suffix
                .iter()
                .take_while(|&&byte| match alphabet {
                    0 => byte.is_ascii_alphanumeric(),
                    1 => byte.is_ascii_alphanumeric() || byte == b'_',
                    2 => token_char(byte),
                    _ => byte.is_ascii_uppercase() || byte.is_ascii_digit(),
                })
                .count();
            if length >= minimum
                && (!exact || length == minimum)
                && !suffix.get(length).is_some_and(|&byte| token_char(byte))
            {
                spans.push(SecretSpan { start: offset, end: offset + prefix.len() + length, rule });
            }
        }
    }
    for (offset, _) in text.match_indices("-----BEGIN ") {
        let suffix = &text[offset + 11..];
        if let Some(end) = suffix.find("-----") {
            let label = &suffix[..end];
            if matches!(
                label,
                "PRIVATE KEY"
                    | "RSA PRIVATE KEY"
                    | "EC PRIVATE KEY"
                    | "DSA PRIVATE KEY"
                    | "OPENSSH PRIVATE KEY"
                    | "ENCRYPTED PRIVATE KEY"
            ) {
                let header_end = offset + 11 + end + 5;
                let end_marker = format!("-----END {label}-----");
                let block_end = text[header_end..]
                    .find(&end_marker)
                    .map(|found| header_end + found + end_marker.len())
                    .unwrap_or_else(|| truncated_pem_end(text, header_end));
                spans.push(SecretSpan { start: offset, end: block_end, rule: "private_key" });
            }
        }
    }
    for (offset, _) in text.match_indices("://") {
        let matched_scheme = [
            "http",
            "https",
            "postgres",
            "postgresql",
            "mysql",
            "mariadb",
            "mongodb+srv",
            "mongodb",
            "rediss",
            "redis",
            "amqps",
            "amqp",
        ]
        .into_iter()
        .find(|scheme| {
            offset
                .checked_sub(scheme.len())
                .and_then(|start| text.get(start..offset))
                .is_some_and(|value| value.eq_ignore_ascii_case(scheme))
        });
        let Some(scheme) = matched_scheme else {
            continue;
        };
        let allow_empty_user = matches!(scheme, "redis" | "rediss");
        let authority = text[offset + 3..]
            .split(['/', '?', '#', ' ', '\n', '\r', '\t', '"', '\''])
            .next()
            .unwrap_or_default();
        let Some((credentials, raw_host)) = authority.rsplit_once('@') else { continue };
        let host = raw_host.trim_end_matches([')', '>', ',', ';', '.']);
        let host = if host.starts_with('[') { host } else { host.trim_end_matches(']') };
        let Some((user, password)) = credentials.split_once(':') else { continue };
        if (!user.is_empty() || allow_empty_user)
            && !host.is_empty()
            && !password.is_empty()
            && ![("user", "pass"), ("username", "password")]
                .iter()
                .any(|(u, p)| user.eq_ignore_ascii_case(u) && password.eq_ignore_ascii_case(p))
            && ![
                "<", ">", "*", "${", "{{", "%3c", "%3e", "&lt;", "&gt;", "&#60;", "&#62;",
                "&#x3c;", "&#x3e;",
            ]
            .iter()
            .any(|part| {
                credentials
                    .as_bytes()
                    .windows(part.len())
                    .any(|value| value.eq_ignore_ascii_case(part.as_bytes()))
            })
            && !["token", "password", "secret", "changeme", "example"]
                .iter()
                .any(|value| password.eq_ignore_ascii_case(value))
        {
            let password_start = offset + 3 + user.len() + 1;
            spans.push(SecretSpan {
                start: password_start,
                end: password_start + password.len(),
                rule: "url_basic_auth",
            });
        }
    }
    spans
}

fn escaped_boundary(before: &str) -> bool {
    if ["\\n", "\\r", "\\t", "\\b", "\\f"].iter().any(|value| before.ends_with(value)) {
        return true;
    }
    before
        .get(before.len().saturating_sub(6)..)
        .and_then(|value| value.strip_prefix("\\u"))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .and_then(char::from_u32)
        .is_some_and(|value| !value.is_ascii() || !token_char(value as u8))
}

fn token_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

#[cfg(test)]
mod tests;
