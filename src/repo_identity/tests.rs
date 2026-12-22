use super::*;
#[cfg(unix)]
use std::fs;

#[cfg(unix)]
#[test]
fn timed_out_probe_stops_its_process_group_and_reaps_child() {
    let temp = tempfile::tempdir().unwrap();
    let parent_pid = temp.path().join("parent.pid");
    let child_pid = temp.path().join("child.pid");
    let started = Instant::now();
    let result = probe_output(
        Command::new("/bin/sh")
            .args(["-c", "echo $$ > \"$1\"; sleep 30 & echo $! > \"$2\"; wait", "probe"])
            .arg(&parent_pid)
            .arg(&child_pid),
        Duration::from_millis(200),
        GitProbe::Optional,
    );
    assert!(result.is_err());
    assert!(started.elapsed() < Duration::from_secs(3));
    for path in [parent_pid, child_pid] {
        let pid = fs::read_to_string(path).unwrap();
        let output =
            Command::new("/bin/ps").args(["-p", pid.trim(), "-o", "stat="]).output().unwrap();
        assert!(output.stdout.is_empty(), "probe process remains: {pid}");
    }
}

#[test]
fn reads_branch_and_head_commit_and_tolerates_detached_head() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_str().unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-C",
                root,
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    git(&["init", "-q", "-b", "feature/x"]);
    assert_eq!(
        RepoIdentityCache::default().resolve_git_head(Some(root)).unwrap().head_commit,
        None
    );
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    let head = RepoIdentityCache::default().resolve_git_head(Some(root)).unwrap();
    assert_eq!(head.branch.as_deref(), Some("feature/x"));
    assert!(head.head_commit.as_deref().is_some_and(is_commit_id));
    assert!(head.committed_at_ms.is_some_and(|ts| ts > 0));
    git(&["checkout", "-q", "--detach"]);
    let detached = RepoIdentityCache::default().resolve_git_head(Some(root)).unwrap();
    assert_eq!(detached.branch, None);
    assert_eq!(detached.head_commit, head.head_commit);
    assert_eq!(detached.committed_at_ms, head.committed_at_ms);
    assert_eq!(
        RepoIdentityCache::default().resolve_git_head(Some("/nonexistent-recall-dir")).unwrap(),
        GitHead::default()
    );
}

#[test]
fn reads_head_commit_when_log_show_signature_is_enabled() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_str().unwrap();
    let run_git = |args: &[&str]| {
        let output = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-C",
                root,
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    run_git(&["init", "-q", "-b", "main"]);
    run_git(&["config", "log.showSignature", "true"]);
    let empty_tree = run_git(&["hash-object", "-t", "tree", "/dev/null"]);
    let raw_commit = format!(
        "tree {empty_tree}\n\
author t <t@example.com> 1700000000 +0000\n\
committer t <t@example.com> 1700000000 +0000\n\
gpgsig -----BEGIN PGP SIGNATURE-----\n\
 \n\
 invalid\n\
 -----END PGP SIGNATURE-----\n\
\n\
signed\n"
    );
    let mut child = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-C", root, "hash-object", "-t", "commit", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.as_mut().unwrap().write_all(raw_commit.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let oid = String::from_utf8(out.stdout).unwrap().trim().to_string();
    run_git(&["update-ref", "HEAD", &oid]);

    let head = RepoIdentityCache::default().resolve_git_head(Some(root)).unwrap();
    assert_eq!(head.head_commit.as_deref(), Some(oid.as_str()));
    assert_eq!(head.committed_at_ms, Some(1_700_000_000_000));
    assert_eq!(head.branch.as_deref(), Some("main"));
}

#[test]
fn normalizes_github_remote_urls() {
    for url in [
        "https://github.com/samzong/Recall.git",
        "git@github.com:samzong/Recall.git",
        "ssh://git@github.com/samzong/Recall.git",
        "github.com/samzong/Recall",
    ] {
        let identity = normalize_remote_url(url).unwrap();
        assert_eq!(identity.remote, "github.com/samzong/Recall");
        assert_eq!(identity.slug, "samzong/Recall");
        assert_eq!(identity.name, "Recall");
    }
}

#[test]
fn normalizes_non_github_remote_urls() {
    let cases = [
        ("git@gitlab.com:group/subgroup/app.git", "gitlab.com/group/subgroup/app"),
        ("ssh://git@git.internal.example:2222/team/app.git", "git.internal.example/team/app"),
        ("https://GitLab.com/group/app", "gitlab.com/group/app"),
        ("https://bitbucket.org/team/app.git", "bitbucket.org/team/app"),
    ];
    for (url, expected_remote) in cases {
        let identity = normalize_remote_url(url).unwrap();
        assert_eq!(identity.remote, expected_remote, "{url}");
        assert_eq!(identity.name, "app", "{url}");
    }
}

#[cfg(unix)]
#[test]
fn resolves_symlink_before_parent_components() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("actual/child")).unwrap();
    std::os::unix::fs::symlink(temp.path().join("actual/child"), temp.path().join("link")).unwrap();
    let target = RepoIdentityCache::default()
        .resolve_file("link/../file.rs", temp.path().to_str())
        .unwrap()
        .unwrap();
    assert_eq!(
        Path::new(&target.absolute_path),
        temp.path().canonicalize().unwrap().join("actual/file.rs")
    );
}

#[test]
fn git_metadata_probe_timeout_defaults_to_60s_and_bounds_override() {
    assert_eq!(parse_git_metadata_probe_timeout(None), Duration::from_secs(60));
    assert_eq!(parse_git_metadata_probe_timeout(Some("")), Duration::from_secs(60));
    assert_eq!(parse_git_metadata_probe_timeout(Some("0")), Duration::from_secs(60));
    assert_eq!(parse_git_metadata_probe_timeout(Some("601")), Duration::from_secs(60));
    assert_eq!(parse_git_metadata_probe_timeout(Some("abc")), Duration::from_secs(60));
    assert_eq!(parse_git_metadata_probe_timeout(Some("2")), Duration::from_secs(2));
    assert_eq!(parse_git_metadata_probe_timeout(Some(" 600 ")), Duration::from_secs(600));
}
