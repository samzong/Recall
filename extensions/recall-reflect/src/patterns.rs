use crate::model::{ObservedPattern, TimelineMoment};

pub(crate) fn detect_observed_patterns(moments: &[TimelineMoment]) -> Vec<ObservedPattern> {
    let scope_signals = [
        "scope",
        "don't expand",
        "do not expand",
        "keep it small",
        "范围",
        "不要扩",
        "别扩",
        "收窄",
        "只改",
        "不要顺手",
    ];

    let matched: Vec<&str> = moments
        .iter()
        .filter(|m| {
            let lower = m.summary.to_lowercase();
            scope_signals.iter().any(|sig| lower.contains(&sig.to_lowercase()))
        })
        .map(|m| m.id.as_str())
        .collect();

    if matched.len() >= 2 {
        vec![ObservedPattern {
            id: "pattern-scope-boundary".to_string(),
            summary: "Scope boundary reminders appeared in multiple timeline moments.".to_string(),
            timeline_moments: matched.into_iter().map(String::from).collect(),
            discussion_prompt:
                "Is this a real workflow issue worth calibrating, or are these unrelated scope reminders?"
                    .to_string(),
        }]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::detect_observed_patterns;
    use crate::model::TimelineMoment;

    #[test]
    fn scope_patterns_include_repeated_chinese_reminders() {
        let moment = |id: &str, summary: &str| TimelineMoment {
            id: id.into(),
            timestamp: 0,
            source: "codex".into(),
            session_id: "session".into(),
            session_title: "Scope correction".into(),
            role: "user".into(),
            summary: summary.into(),
        };
        for signal in ["范围", "不要扩", "别扩", "收窄", "只改", "不要顺手"] {
            let first = moment("first", signal);
            let unrelated = moment("unrelated", "继续执行");
            assert!(detect_observed_patterns(&[first.clone(), unrelated.clone()]).is_empty());
            let second = moment("second", signal);
            let patterns = detect_observed_patterns(&[first, unrelated, second]);
            assert_eq!(patterns.len(), 1, "{signal}");
            assert_eq!(patterns[0].timeline_moments, ["first", "second"], "{signal}");
            let mixed =
                detect_observed_patterns(&[moment("chinese", signal), moment("english", "SCOPE")]);
            assert_eq!(mixed.len(), 1, "{signal}");
        }
    }
}
