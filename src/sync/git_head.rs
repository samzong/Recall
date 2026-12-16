use std::time::{SystemTime, UNIX_EPOCH};

use crate::repo_identity::GitHead;

const LIVE_GIT_HEAD_WINDOW_MS: i64 = 2 * 60 * 60 * 1_000;
const GIT_HEAD_CLOCK_SKEW_MS: i64 = 60 * 1_000;

pub(super) fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

pub(super) fn session_is_live_for_git_head(
    started_at_ms: i64,
    updated_at_ms: Option<i64>,
    now_ms: i64,
) -> bool {
    let last_activity_ms = updated_at_ms.unwrap_or(started_at_ms);
    last_activity_ms > 0
        && now_ms >= last_activity_ms.saturating_sub(GIT_HEAD_CLOCK_SKEW_MS)
        && now_ms.saturating_sub(last_activity_ms) <= LIVE_GIT_HEAD_WINDOW_MS
}

fn is_default_or_trunk_branch(branch: &str, default_branch: Option<&str>) -> bool {
    default_branch == Some(branch) || matches!(branch, "main" | "master" | "trunk")
}

pub(super) fn select_live_git_head(
    started_at_ms: i64,
    updated_at_ms: Option<i64>,
    now_ms: i64,
    head: &GitHead,
) -> (Option<&str>, Option<&str>) {
    if !session_is_live_for_git_head(started_at_ms, updated_at_ms, now_ms) {
        return (None, None);
    }
    let last_activity_ms = updated_at_ms.unwrap_or(started_at_ms);
    let branch = head.branch.as_deref();
    let commit = match (branch, head.head_commit.as_deref(), head.committed_at_ms) {
        (Some(branch_name), Some(sha), Some(committed_at_ms))
            if !is_default_or_trunk_branch(branch_name, head.default_branch.as_deref())
                && committed_at_ms >= started_at_ms.saturating_sub(GIT_HEAD_CLOCK_SKEW_MS)
                && committed_at_ms <= last_activity_ms.saturating_add(GIT_HEAD_CLOCK_SKEW_MS) =>
        {
            Some(sha)
        }
        _ => None,
    };
    (branch, commit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(
        branch: Option<&str>,
        sha: Option<&str>,
        ts: Option<i64>,
        default: Option<&str>,
    ) -> GitHead {
        GitHead {
            branch: branch.map(str::to_string),
            head_commit: sha.map(str::to_string),
            committed_at_ms: ts,
            default_branch: default.map(str::to_string),
        }
    }

    #[test]
    fn skips_stale_sessions_and_default_branch_and_pre_session_commits() {
        let now = 1_800_000_000_000_i64;
        let feature_head =
            head(Some("feat/x"), Some("a".repeat(40).as_str()), Some(now - 60_000), Some("main"));
        let forty_seven_days_ago = now - 47 * 24 * 60 * 60 * 1_000;
        assert_eq!(
            select_live_git_head(
                forty_seven_days_ago,
                Some(forty_seven_days_ago),
                now,
                &feature_head
            ),
            (None, None)
        );

        let main_head =
            head(Some("main"), Some("b".repeat(40).as_str()), Some(now - 10_000), Some("main"));
        assert_eq!(
            select_live_git_head(now - 300_000, Some(now - 1_000), now, &main_head),
            (Some("main"), None)
        );

        let custom_default = head(
            Some("release"),
            Some("c".repeat(40).as_str()),
            Some(now - 10_000),
            Some("release"),
        );
        assert_eq!(
            select_live_git_head(now - 300_000, Some(now - 1_000), now, &custom_default),
            (Some("release"), None)
        );

        let pre_session = head(
            Some("feat/new"),
            Some("d".repeat(40).as_str()),
            Some(now - 3_600_000),
            Some("main"),
        );
        assert_eq!(
            select_live_git_head(now - 300_000, Some(now - 1_000), now, &pre_session),
            (Some("feat/new"), None)
        );

        let live_commit =
            head(Some("feat/x"), Some("e".repeat(40).as_str()), Some(now - 30_000), Some("main"));
        assert_eq!(
            select_live_git_head(now - 300_000, Some(now - 1_000), now, &live_commit),
            (Some("feat/x"), Some(live_commit.head_commit.as_deref().unwrap()))
        );

        let later_commit =
            head(Some("feat/x"), Some("f".repeat(40).as_str()), Some(now - 10_000), Some("main"));
        assert_eq!(
            select_live_git_head(now - 900_000, Some(now - 600_000), now, &later_commit),
            (Some("feat/x"), None)
        );
    }
}
