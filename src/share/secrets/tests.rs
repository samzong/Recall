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

#[test]
fn encoded_credentials_are_refused_in_text_and_json() {
    for separator in ["&#95;", "&#x5f;", "&#X5F;", "&UnderBar;"] {
        let encoded = format!("ghp{separator}{}", "A".repeat(36));
        for warnings in [
            scan_output("s1", &encoded),
            scan_json_output("s1", &serde_json::json!({"content": encoded})),
            scan_json_output(
                "s1",
                &serde_json::json!({"raw": serde_json::json!({"content": encoded}).to_string()}),
            ),
        ] {
            assert_eq!(warnings.len(), 1);
            assert_eq!(warnings[0].rule_id, "github_token");
            assert_eq!(warnings[0].count, 1);
            assert!(refuse(&warnings, None).is_err());
        }
    }
    let mixed = format!("ghp_{} ghp&#95;{}", "A".repeat(36), "B".repeat(36));
    assert_eq!(scan_output("s1", &mixed)[0].count, 2);
}

#[test]
fn basic_auth_scheme_case_and_unicode_preserve_placeholder_policy() {
    for scheme in ["http", "HTTP", "hTtP", "https", "HTTPS", "hTtPs"] {
        for prefix in ["", "中", "中文", "🚀", "前缀🚀 "] {
            let warnings = scan_output(
                "s1",
                &format!("{prefix}{scheme}://alice:a-long-random-password@example.com"),
            );
            assert_eq!(warnings.len(), 1);
            assert_eq!(warnings[0].rule_id, "url_basic_auth");
            for credentials in [
                "user:pass",
                "USERNAME:PASSWORD",
                "alice:<token>",
                "alice:%3Ctoken%3E",
                "alice:***",
                "alice:${TOKEN}",
                "alice:{{TOKEN}}",
                "alice:SECRET",
            ] {
                assert!(
                    scan_output("s1", &format!("{prefix}{scheme}://{credentials}@example.com"))
                        .is_empty()
                );
            }
        }
    }
}

#[test]
fn inline_markdown_splits_and_database_uris_are_refused() {
    let suffix = "A".repeat(36);
    for text in [
        format!("ghp_**{suffix}**"),
        format!("ghp_*{suffix}*"),
        format!("ghp_~~{suffix}~~"),
        format!("ghp_[{suffix}](https://example.com)"),
        format!("ghp_`{suffix}`"),
        format!("ghp\\_{suffix}"),
        format!("![ghp_**{suffix}**](https://example.com/x.png)"),
    ] {
        let warnings = scan_output("s1", &text);
        assert_eq!(warnings.len(), 1, "{text}");
        assert_eq!(warnings[0].rule_id, "github_token", "{text}");
    }
    for html in [
        format!("<p>ghp_<strong>{suffix}</strong></p>"),
        format!("<p>ghp_<a href=\"https://example.com\">{suffix}</a></p>"),
        format!("<p>ghp_<em>{suffix}</em></p>"),
    ] {
        let warnings = scan_rendered_output("s1", &html);
        assert_eq!(warnings.len(), 1, "{html}");
        assert_eq!(warnings[0].rule_id, "github_token", "{html}");
    }
    assert!(scan_output("s1", &format!("ghp_\n\n{suffix}")).is_empty());
    assert!(scan_output("s1", &format!("ghp_<span>{suffix}</span>")).is_empty());
    assert!(scan_rendered_output("s1", &format!("<p>ghp_</p><p>{suffix}</p>")).is_empty());

    for uri in [
        "postgres://admin:a-long-random-password@db.example.com:5432/app",
        "POSTGRESQL://admin:a-long-random-password@db.example.com/app",
        "mysql://root:a-long-random-password@127.0.0.1:3306/app",
        "mariadb://svc:a-long-random-password@db.internal/app",
        "mongodb://svc:a-long-random-password@mongo.internal/app",
        "mongodb+srv://svc:a-long-random-password@cluster0.example.net/app",
        "redis://:a-long-random-password@cache.internal:6379/0",
        "rediss://default:a-long-random-password@cache.internal:6379/0",
        "amqps://worker:a-long-random-password@mq.internal/vhost",
        "DATABASE_URL=\"postgres://admin:MyP)ss]rd123@db.example.com:5432/app\"",
        "[db](postgres://admin:sec\\)ret-long-pw@db.example.com/app)",
        "postgres://admin:a-long-random-password@[::1]",
    ] {
        let warnings = scan_output("s1", uri);
        assert_eq!(warnings.len(), 1, "{uri}");
        assert_eq!(warnings[0].rule_id, "url_basic_auth", "{uri}");
    }
    for safe in [
        "postgres://user:pass@localhost:5432/app",
        "redis://:<password>@localhost:6379/0",
        "redis://:password@localhost:6379/0",
        "redis://localhost:6379/0",
        "postgres://admin:a-long-random-password@)",
        "[postgres://admin:a-long-random-password@]",
    ] {
        assert!(scan_output("s1", safe).is_empty(), "{safe}");
    }
}
