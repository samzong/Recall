use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::types::FileTarget;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoIdentity {
    pub(crate) remote: String,
    pub(crate) slug: String,
    pub(crate) name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GitHead {
    pub(crate) branch: Option<String>,
    pub(crate) head_commit: Option<String>,
    pub(crate) committed_at_ms: Option<i64>,
    pub(crate) default_branch: Option<String>,
}

#[derive(Default)]
pub(crate) struct RepoIdentityCache {
    by_directory: HashMap<String, Option<RepoIdentity>>,
    by_toplevel: HashMap<String, Option<RepoIdentity>>,
    heads: HashMap<String, GitHead>,
    file_roots: HashMap<PathBuf, Option<String>>,
}

impl RepoIdentityCache {
    pub(crate) fn resolve_file(
        &mut self,
        path: &str,
        cwd: Option<&str>,
    ) -> Result<Option<FileTarget>> {
        if path.trim().is_empty() || path.contains('\0') || path.starts_with('~') {
            return Ok(None);
        }
        if cfg!(not(windows))
            && (path.starts_with("\\\\")
                || (path.as_bytes().get(1) == Some(&b':')
                    && path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)))
        {
            return Ok(None);
        }
        let path = Path::new(path);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            if path.has_root() {
                return Ok(None);
            }
            let Some(cwd) = cwd else { return Ok(None) };
            let cwd = Path::new(cwd);
            if !cwd.is_absolute() {
                return Ok(None);
            }
            cwd.join(path)
        };
        let Some(absolute) = normalize_file_path(&absolute) else { return Ok(None) };
        let Some(parent) =
            absolute.parent().and_then(|parent| parent.ancestors().find(|dir| dir.is_dir()))
        else {
            return Ok(None);
        };
        let root = match self.file_roots.get(parent) {
            Some(root) => root.clone(),
            None => {
                let root = match parent.to_str() {
                    Some(parent) => git_toplevel(parent)?,
                    None => None,
                };
                self.file_roots.insert(parent.to_path_buf(), root.clone());
                root
            }
        };
        let identity =
            root.as_deref().map(|root| self.resolve_toplevel(root)).transpose()?.flatten();
        let relative = root
            .as_deref()
            .and_then(|root| absolute.strip_prefix(root).ok())
            .and_then(Path::to_str)
            .map(str::to_string);
        let Some(absolute_path) = absolute.to_str() else { return Ok(None) };
        Ok(Some(FileTarget {
            absolute_path: absolute_path.to_string(),
            repo_root: root,
            repo_relative_path: relative,
            repo_remote: identity.map(|repo| repo.remote),
        }))
    }

    pub(crate) fn resolve_git_head(&mut self, directory: Option<&str>) -> Result<GitHead> {
        let Some(directory) = directory.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(GitHead::default());
        };
        let Some(toplevel) = git_toplevel(directory)? else { return Ok(GitHead::default()) };
        if let Some(head) = self.heads.get(&toplevel) {
            return Ok(head.clone());
        }
        let head = GitProbe::Optional.git_head(&toplevel)?;
        self.heads.insert(toplevel, head.clone());
        Ok(head)
    }

    pub(crate) fn resolve(&mut self, directory: Option<&str>) -> Result<Option<RepoIdentity>> {
        let Some(directory) = directory else { return Ok(None) };
        let directory = directory.trim();
        if directory.is_empty() {
            return Ok(None);
        }
        if let Some(identity) = self.by_directory.get(directory) {
            return Ok(identity.clone());
        }

        let Some(toplevel) = git_toplevel(directory)? else {
            self.by_directory.insert(directory.to_string(), None);
            return Ok(None);
        };

        let identity = self.resolve_toplevel(&toplevel)?;
        self.by_directory.insert(directory.to_string(), identity.clone());
        Ok(identity)
    }

    fn resolve_toplevel(&mut self, toplevel: &str) -> Result<Option<RepoIdentity>> {
        if let Some(identity) = self.by_toplevel.get(toplevel) {
            return Ok(identity.clone());
        }
        let identity = origin_identity(toplevel)?;
        self.by_toplevel.insert(toplevel.to_string(), identity.clone());
        Ok(identity)
    }
}

fn normalize_file_path(path: &Path) -> Option<PathBuf> {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other.as_os_str()),
        }
        if result.exists() || result.is_symlink() {
            result = std::fs::canonicalize(&result).ok()?;
        }
    }
    Some(result)
}

#[derive(Clone, Copy)]
pub(crate) enum GitProbe {
    Optional,
    Required,
}

impl GitProbe {
    pub(crate) fn toplevel(self, directory: &str) -> Result<Option<String>> {
        if !Path::new(directory).is_dir() {
            return Ok(None);
        }
        git_output(["-C", directory, "rev-parse", "--show-toplevel"], self).with_context(|| {
            format!("cannot probe Git repository root for directory {directory:?}")
        })
    }

    pub(crate) fn origin_identity(self, toplevel: &str) -> Result<Option<RepoIdentity>> {
        Ok(git_output(["-C", toplevel, "remote", "get-url", "origin"], self)
            .with_context(|| format!("cannot probe Git origin for directory {toplevel:?}"))?
            .and_then(|url| normalize_remote_url(&url)))
    }
}

impl GitProbe {
    pub(crate) fn git_head(self, toplevel: &str) -> Result<GitHead> {
        let log_out =
            git_output(["-C", toplevel, "log", "-1", "--format=%H%n%ct", "HEAD"], self)
                .with_context(|| format!("cannot probe Git HEAD for directory {toplevel:?}"))?;
        let (head_commit, committed_at_ms) = match log_out {
            Some(text) => {
                let mut lines = text.lines();
                let commit = lines.next().map(str::trim).filter(|value| is_commit_id(value));
                let committed_at_ms = commit.and_then(|_| {
                    lines
                        .next()
                        .and_then(|value| value.trim().parse::<i64>().ok())
                        .and_then(|seconds| seconds.checked_mul(1_000))
                });
                (commit.map(str::to_string), committed_at_ms)
            }
            None => (None, None),
        };
        let branch =
            git_output(["-C", toplevel, "symbolic-ref", "--quiet", "--short", "HEAD"], self)
                .with_context(|| format!("cannot probe Git branch for directory {toplevel:?}"))?;
        let default_branch = git_output(
            ["-C", toplevel, "symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"],
            self,
        )
        .with_context(|| format!("cannot probe Git default branch for directory {toplevel:?}"))?
        .map(|value| value.strip_prefix("origin/").unwrap_or(&value).to_string())
        .filter(|value| !value.is_empty());
        Ok(GitHead { branch, head_commit, committed_at_ms, default_branch })
    }
}

fn is_commit_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn git_toplevel(directory: &str) -> Result<Option<String>> {
    GitProbe::Optional.toplevel(directory)
}

pub(crate) fn origin_identity(toplevel: &str) -> Result<Option<RepoIdentity>> {
    GitProbe::Optional.origin_identity(toplevel)
}

/// Parses any Git remote form into a host-qualified identity:
/// `scheme://[user@]host[:port]/path`, scp-like `[user@]host:path`, and bare
/// `host/path`. GitHub inputs keep the exact `github.com/owner/repo` shape that
/// is already persisted in `sessions.repo_remote`, so widening host support
/// does not rewrite existing rows.
pub(crate) fn normalize_remote_url(url: &str) -> Option<RepoIdentity> {
    let (host, path) = split_host_and_path(url.trim())?;
    let slug = normalize_slug(path)?;
    let name = slug.rsplit('/').next()?.to_string();
    Some(RepoIdentity { remote: format!("{host}/{slug}"), slug, name })
}

/// Normalizes an `owner/repo` selector, keeping extra path segments so GitLab
/// subgroups survive. Returns `None` for anything that is not a bare slug.
pub(crate) fn normalize_slug(value: &str) -> Option<String> {
    let value = value.trim().trim_matches('/');
    let value = value.strip_suffix(".git").unwrap_or(value);
    let segments: Vec<&str> = value.split('/').map(str::trim).collect();
    if segments.len() < 2 || segments.iter().any(|segment| segment.is_empty()) {
        return None;
    }
    Some(segments.join("/"))
}

fn split_host_and_path(url: &str) -> Option<(String, &str)> {
    if url.is_empty() {
        return None;
    }

    let scheme_relative = ["https://", "http://", "ssh://", "git://", "git+ssh://"]
        .iter()
        .find_map(|scheme| url.strip_prefix(scheme));

    if let Some(rest) = scheme_relative {
        let (authority, path) = strip_userinfo(rest).split_once('/')?;
        return Some((normalize_host(authority)?, path));
    }

    let rest = strip_userinfo(url);
    // scp-like remotes put the path after a colon; a bare `host/owner/repo`
    // splits on the first slash instead.
    let (authority, path) = rest.split_once(':').or_else(|| rest.split_once('/'))?;
    Some((normalize_host(authority)?, path))
}

fn strip_userinfo(value: &str) -> &str {
    value.split_once('@').map(|(_, rest)| rest).unwrap_or(value)
}

fn normalize_host(authority: &str) -> Option<String> {
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    };
    let host = host.trim().trim_end_matches('.');
    if host.is_empty() || !host_looks_like_host(host) {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// Guards the schemeless forms: without this, the slug `group/subgroup/repo`
/// would be read as host `group` plus path `subgroup/repo`.
fn host_looks_like_host(host: &str) -> bool {
    host.contains('.') || host.eq_ignore_ascii_case("localhost")
}

pub(crate) const GIT_METADATA_PROBE_TIMEOUT: Duration = Duration::from_secs(60);

fn git_output<const N: usize>(args: [&str; N], probe: GitProbe) -> Result<Option<String>> {
    probe_output(
        Command::new("git")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env_remove("GIT_CONFIG")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_IMPLICIT_WORK_TREE")
            .env_remove("GIT_GRAFT_FILE")
            .env_remove("GIT_NO_REPLACE_OBJECTS")
            .env_remove("GIT_REPLACE_REF_BASE")
            .env_remove("GIT_PREFIX")
            .env_remove("GIT_SHALLOW_FILE")
            .args(args),
        GIT_METADATA_PROBE_TIMEOUT,
        probe,
    )
}

fn stop_probe(child: &mut Child) -> Result<()> {
    #[cfg(unix)]
    {
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let killed = child.kill();
    let reaped = child.wait();
    reaped.context("failed to reap Git metadata probe")?;
    killed.context("failed to stop Git metadata probe")
}

fn probe_output(
    command: &mut Command,
    timeout: Duration,
    probe: GitProbe,
) -> Result<Option<String>> {
    let mut output = tempfile::tempfile().context("cannot capture Git metadata probe output")?;
    command.stdin(Stdio::null()).stdout(output.try_clone()?).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let started = Instant::now();
    let mut poll_delay = Duration::from_micros(200);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => match probe {
            GitProbe::Optional => return Ok(None),
            GitProbe::Required => return Err(error).context("cannot start Git metadata probe"),
        },
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(poll_delay);
                poll_delay = (poll_delay * 2).min(Duration::from_millis(5));
            }
            Ok(None) => {
                stop_probe(&mut child)?;
                anyhow::bail!(
                    "Git metadata probe timed out after {}s; it may be blocked by folder permissions or a stalled Git process. The operation was stopped; this is not evidence of index corruption. Check folder permissions, operating system privacy controls, and whether Git responds in the reported directory, then retry. Read commands can use `--project all` to bypass automatic project inference.",
                    timeout.as_secs()
                );
            }
            Err(error) => {
                stop_probe(&mut child)?;
                return Err(error).context("cannot wait for Git metadata probe");
            }
        }
    };
    if !status.success() {
        return Ok(None);
    }
    output.rewind()?;
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes)?;
    let Ok(value) = String::from_utf8(bytes) else { return Ok(None) };
    let value = value.trim();
    Ok(if value.is_empty() { None } else { Some(value.to_string()) })
}

#[cfg(test)]
mod tests {
    use super::*;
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
        std::os::unix::fs::symlink(temp.path().join("actual/child"), temp.path().join("link"))
            .unwrap();
        let target = RepoIdentityCache::default()
            .resolve_file("link/../file.rs", temp.path().to_str())
            .unwrap()
            .unwrap();
        assert_eq!(
            Path::new(&target.absolute_path),
            temp.path().canonicalize().unwrap().join("actual/file.rs")
        );
    }
}
