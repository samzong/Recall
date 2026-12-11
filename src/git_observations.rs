use serde::{Deserialize, Serialize};

#[cfg(test)]
use crate::types::SessionEventRecord;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GitCommandObservation {
    pub(crate) event_seq: u32,
    pub(crate) action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pr_url: Option<String>,
}

#[cfg(test)]
pub(crate) fn extract_git_observations(
    events: &[SessionEventRecord],
) -> Vec<GitCommandObservation> {
    extract_from_rows(
        events.iter().map(|event| (event.event_seq, event.target.clone(), event.summary.clone())),
    )
}

pub(crate) fn extract_from_rows(
    rows: impl IntoIterator<Item = (u32, Option<String>, Option<String>)>,
) -> Vec<GitCommandObservation> {
    let mut observations = Vec::new();
    for (event_seq, target, summary) in rows {
        let texts: Vec<&str> =
            [target.as_deref(), summary.as_deref()].into_iter().flatten().collect();
        let Some(action) = texts.iter().find_map(|text| classify(text)) else { continue };
        let branch = texts.iter().find_map(|text| branch_for(&action, text));
        let commit_sha = (matches!(action, Action::Commit | Action::Push))
            .then(|| texts.iter().find_map(|text| commit_sha(text)))
            .flatten();
        let pr_url = matches!(action, Action::PrCreate | Action::PrMerge)
            .then(|| texts.iter().find_map(|text| pr_url(text)))
            .flatten();
        observations.push(GitCommandObservation {
            event_seq,
            action: action.label().to_string(),
            branch,
            commit_sha,
            pr_url,
        });
    }
    observations
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Commit,
    Push,
    BranchCreate,
    PrCreate,
    PrMerge,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Push => "push",
            Self::BranchCreate => "branch_create",
            Self::PrCreate => "pr_create",
            Self::PrMerge => "pr_merge",
        }
    }
}

fn subcommand<'a>(tokens: &[&'a str], program: usize) -> Option<(usize, &'a str)> {
    let mut index = program + 1;
    while let Some(token) = tokens.get(index) {
        match *token {
            "-C" | "-c" | "--git-dir" | "--work-tree" => index += 2,
            flag if flag.starts_with('-') => index += 1,
            name => return Some((index, name)),
        }
    }
    None
}

fn classify(text: &str) -> Option<Action> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    for (index, token) in tokens.iter().enumerate() {
        if index > 0 && !starts_command(tokens[index - 1]) {
            continue;
        }
        let program = clean(token).rsplit('/').next().unwrap_or(token);
        match program {
            "git" => {
                let Some((at, name)) = subcommand(&tokens, index) else { continue };
                match name {
                    "commit" => return Some(Action::Commit),
                    "push" => return Some(Action::Push),
                    "checkout" if tokens[at + 1..].contains(&"-b") => {
                        return Some(Action::BranchCreate);
                    }
                    "switch"
                        if tokens[at + 1..].iter().any(|t| matches!(*t, "-c" | "--create")) =>
                    {
                        return Some(Action::BranchCreate);
                    }
                    _ => {}
                }
            }
            "gh" if tokens.get(index + 1) == Some(&"pr") => match tokens.get(index + 2) {
                Some(&"create") => return Some(Action::PrCreate),
                Some(&"merge") => return Some(Action::PrMerge),
                _ => {}
            },
            _ => {}
        }
    }
    None
}

fn starts_command(previous: &str) -> bool {
    previous.ends_with(';')
        || matches!(
            previous,
            "&&" | "||"
                | "|"
                | "$"
                | "("
                | "then"
                | "do"
                | "sudo"
                | "-c"
                | "-lc"
                | "-ic"
                | "-ilc"
                | "-lic"
        )
}

fn clean(token: &str) -> &str {
    token.trim_matches(|c: char| matches!(c, '"' | '\'' | ';' | ',' | '`' | '(' | ')'))
}

fn branch_for(action: &Action, text: &str) -> Option<String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    match action {
        Action::BranchCreate => {
            let flag = tokens.iter().position(|t| matches!(*t, "-b" | "-c" | "--create"))?;
            tokens.get(flag + 1).map(|t| clean(t).to_string()).filter(|b| !b.is_empty())
        }
        Action::Push => {
            let at = tokens.iter().position(|t| *t == "push")?;
            let positionals: Vec<&str> =
                tokens[at + 1..].iter().copied().filter(|t| !t.starts_with('-')).collect();
            let target = positionals.get(1).copied()?;
            let target = clean(target);
            let target = target.rsplit(':').next().unwrap_or(target);
            let target = target.strip_prefix("refs/heads/").unwrap_or(target);
            (!target.is_empty() && target != "HEAD").then(|| target.to_string())
        }
        Action::Commit => {
            let open = text.find('[')?;
            let close = text[open..].find(']')? + open;
            let mut parts = text[open + 1..close].split_whitespace();
            let branch = parts.next()?;
            parts.next()?;
            Some(branch.to_string())
        }
        Action::PrCreate | Action::PrMerge => None,
    }
}

fn is_sha(token: &str) -> bool {
    (7..=40).contains(&token.len()) && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn commit_sha(text: &str) -> Option<String> {
    if let Some(open) = text.find('[')
        && let Some(close) = text[open..].find(']')
        && let Some(last) = text[open + 1..open + close].split_whitespace().last()
        && is_sha(last)
    {
        return Some(last.to_string());
    }
    text.split_whitespace()
        .map(clean)
        .find(|token| matches!(token.len(), 40) && is_sha(token))
        .map(str::to_string)
}

fn pr_url(text: &str) -> Option<String> {
    text.split_whitespace().map(clean).find_map(|token| {
        let url = token.strip_prefix("https://").or_else(|| token.strip_prefix("http://"))?;
        (url.contains("/pull/") || url.contains("/merge_requests/")).then(|| token.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(seq: u32, target: Option<&str>, summary: Option<&str>) -> SessionEventRecord {
        SessionEventRecord {
            event_seq: seq,
            kind: "command".into(),
            actor: "assistant".into(),
            target: target.map(str::to_string),
            summary: summary.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn extracts_commit_push_branch_and_pull_request_observations() {
        let events = [
            event(1, Some("git checkout -b feat/idempotency"), None),
            event(
                2,
                Some("git commit -m 'add table'"),
                Some("[feat/idempotency 1a2b3c4] add table"),
            ),
            event(3, Some("git -C /repo push -u origin feat/idempotency"), None),
            event(4, Some("gh pr create --fill"), Some("https://github.com/acme/api/pull/418")),
            event(5, Some("ls -la"), None),
            event(6, Some("bash -lc \"cd repo && git commit -m x\""), None),
        ];
        let found = extract_git_observations(&events);
        assert_eq!(found.len(), 5);
        assert_eq!(found[4].action, "commit");
        assert_eq!(found[0].action, "branch_create");
        assert_eq!(found[0].branch.as_deref(), Some("feat/idempotency"));
        assert_eq!(found[1].action, "commit");
        assert_eq!(found[1].commit_sha.as_deref(), Some("1a2b3c4"));
        assert_eq!(found[1].branch.as_deref(), Some("feat/idempotency"));
        assert_eq!(found[2].action, "push");
        assert_eq!(found[2].branch.as_deref(), Some("feat/idempotency"));
        assert_eq!(found[3].action, "pr_create");
        assert_eq!(found[3].pr_url.as_deref(), Some("https://github.com/acme/api/pull/418"));
    }

    #[test]
    fn ignores_unrelated_commands_and_git_subcommands() {
        let events = [
            event(1, Some("git status"), None),
            event(2, Some("echo git commit is mentioned"), None),
            event(3, Some("gh pr view 5"), None),
        ];
        let found = extract_git_observations(&events);
        assert!(found.is_empty(), "{found:?}");
    }
}
