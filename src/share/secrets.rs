use std::collections::BTreeMap;

use anyhow::{Result, bail};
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
                    [event.target.as_deref(), event.summary.as_deref()].into_iter().flatten()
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

fn scan_text(text: &str, counts: &mut BTreeMap<&'static str, usize>) {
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
                *counts.entry(rule).or_default() += 1;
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
                *counts.entry("private_key").or_default() += 1;
            }
        }
    }
    for prefix in ["https://", "http://"] {
        for (offset, _) in text.match_indices(prefix) {
            let authority = text[offset + prefix.len()..]
                .split(['/', '?', '#', ' ', '\n', '\r', '\t', '"', '\''])
                .next()
                .unwrap_or_default();
            let Some((credentials, host)) = authority.rsplit_once('@') else { continue };
            let Some((user, password)) = credentials.split_once(':') else { continue };
            let user_lower = user.to_ascii_lowercase();
            let password_lower = password.to_ascii_lowercase();
            if !user.is_empty()
                && !host.is_empty()
                && !password.is_empty()
                && !matches!(
                    (user_lower.as_str(), password_lower.as_str()),
                    ("user", "pass") | ("username", "password")
                )
                && !["<", ">", "*", "${", "{{", "%3c", "%3e"]
                    .iter()
                    .any(|part| credentials.to_ascii_lowercase().contains(part))
                && !matches!(
                    password_lower.as_str(),
                    "token" | "password" | "secret" | "changeme" | "example"
                )
            {
                *counts.entry("url_basic_auth").or_default() += 1;
            }
        }
    }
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
mod tests {
    use super::*;

    #[test]
    fn credential_rules_find_values_without_returning_them() {
        for (prefix, length, rule) in [
            ("ghp_", 36, "github_token"),
            ("github_pat_", 82, "github_token"),
            ("gho_", 36, "github_token"),
            ("ghs_", 36, "github_token"),
            ("ghu_", 36, "github_token"),
            ("sk-ant-api03-", 95, "anthropic_api_key"),
            ("sk-proj-", 100, "openai_api_key"),
            ("sk-svcacct-", 100, "openai_api_key"),
            ("sk-", 48, "openai_api_key"),
            ("AKIA", 16, "aws_access_key_id"),
            ("ASIA", 16, "aws_access_key_id"),
            ("AIza", 35, "google_api_key"),
            ("xoxb-", 40, "slack_token"),
            ("xoxa-", 40, "slack_token"),
            ("xoxp-", 40, "slack_token"),
            ("xoxr-", 40, "slack_token"),
            ("xoxs-", 40, "slack_token"),
            ("sk_live_", 24, "stripe_live_key"),
            ("rk_live_", 24, "stripe_live_key"),
            ("hf_", 34, "huggingface_token"),
            ("lin_api_", 40, "linear_api_key"),
            ("npm_", 36, "npm_access_token"),
            ("pypi-AgEIcHlwaS5vcmc", 40, "pypi_upload_token"),
        ] {
            let token = format!("{prefix}{}", "A".repeat(length));
            let mut session = crate::share::test_session("s1");
            session.title = format!("{token} {token}");
            let warnings = scan_session(&session, &[], &[], None);
            assert_eq!(warnings.len(), 1, "rule {rule}");
            assert_eq!(warnings[0].rule_id, rule);
            assert_eq!(warnings[0].count, 2);
            let error = refuse(&warnings, Some("--allow-secrets")).unwrap_err().to_string();
            assert!(!error.contains(&token));
            assert!(error.contains("--allow-secrets"));
        }
    }

    #[test]
    fn pem_basic_auth_and_placeholders_follow_public_scan_policy() {
        let mut counts = BTreeMap::new();
        scan_text(&format!("-----BEGIN {} PRIVATE KEY-----", "RSA"), &mut counts);
        scan_text(&format!("https://alice:{}@example.com", "a-long-random-password"), &mut counts);
        assert_eq!(counts.get("private_key"), Some(&1));
        assert_eq!(counts.get("url_basic_auth"), Some(&1));
        let mut placeholders = BTreeMap::new();
        for text in [
            "https://user:pass@example.com",
            "https://username:password@example.com",
            "https://alice:<token>@example.com",
            "https://alice:***@example.com",
            "ghp_example",
            "AKIAEXAMPLE",
        ] {
            scan_text(text, &mut placeholders);
        }
        assert!(placeholders.is_empty());
    }
}
