use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

use crate::db::search::TimeRange;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SyncWindow {
    Today,
    Week,
    Month,
    #[default]
    All,
}

impl SyncWindow {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Today => Self::Week,
            Self::Week => Self::Month,
            Self::Month => Self::All,
            Self::All => Self::Today,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Week => "7d",
            Self::Month => "30d",
            Self::All => "all",
        }
    }

    pub(crate) fn to_since_cutoff(self) -> Option<i64> {
        let days = match self {
            Self::Today => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::All => return None,
        };
        Some(jiff::Timestamp::now().as_millisecond() - days * 86_400_000)
    }

    pub(crate) fn to_time_range(self) -> TimeRange {
        match self {
            Self::Today => TimeRange::Today,
            Self::Week => TimeRange::Week,
            Self::Month => TimeRange::Month,
            Self::All => TimeRange::All,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct AppConfig {
    #[serde(default)]
    pub(crate) disabled_sources: Vec<String>,
    #[serde(default)]
    pub(crate) sync_window: SyncWindow,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) excluded_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) excluded_remotes: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) project_groups: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) share: Option<ShareConfig>,
}

#[derive(Debug, Default, Deserialize)]
struct TeamPolicy {
    #[serde(default)]
    excluded_remotes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ShareConfig {
    pub(crate) provider: String,
    pub(crate) project_name: String,
    #[serde(default)]
    pub(crate) project_domain: String,
    pub(crate) publish_dir: String,
}

impl AppConfig {
    pub(crate) fn load() -> Result<Self> {
        let path = config_path()?;
        Self::load_from(&path)
    }

    fn load_from(path: &Path) -> Result<Self> {
        let content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(error).with_context(|| format!("failed to read {}", path.display()));
            }
        };
        serde_json::from_str(&content)
            .with_context(|| format!("failed to parse {}", path.display()))
    }

    pub(crate) fn save(&self) -> Result<()> {
        let path = config_path()?;
        self.save_to(&path)
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("config path has no parent: {}", path.display()))?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;

        let content = serde_json::to_vec_pretty(self)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)
            .with_context(|| format!("failed to create temporary file in {}", parent.display()))?;
        temp.write_all(&content)
            .with_context(|| format!("failed to write temporary config in {}", parent.display()))?;
        temp.as_file()
            .sync_all()
            .with_context(|| format!("failed to sync temporary config in {}", parent.display()))?;
        temp.persist(path)
            .map_err(|error| error.error)
            .with_context(|| format!("failed to replace {}", path.display()))?;
        Ok(())
    }

    pub(crate) fn normalize_sources(&mut self, known_sources: &[(String, String)]) {
        self.disabled_sources.retain(|id| known_sources.iter().any(|(known, _)| known == id));
        self.disabled_sources.sort();
        self.disabled_sources.dedup();
    }

    pub(crate) fn is_source_enabled(&self, source_id: &str) -> bool {
        !self.disabled_sources.iter().any(|id| id == source_id)
    }

    pub(crate) fn resolved_project_groups(
        &self,
    ) -> Result<Vec<crate::project_scope::ProjectGroup>> {
        let context = config_path()
            .map_or_else(|_| "config.json".to_string(), |path| path.display().to_string());
        crate::project_scope::parse_project_groups(&self.project_groups)
            .with_context(|| format!("invalid project_groups in {context}"))
    }

    pub(crate) fn effective_excluded_remotes(&self) -> Result<Vec<String>> {
        self.effective_excluded_remotes_with(&team_policy_path()?)
    }

    fn effective_excluded_remotes_with(&self, policy_path: &Path) -> Result<Vec<String>> {
        let policy = match std::fs::read_to_string(policy_path) {
            Ok(content) => serde_json::from_str::<TeamPolicy>(&content)
                .with_context(|| format!("failed to parse {}", policy_path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => TeamPolicy::default(),
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to read {}", policy_path.display()));
            }
        };
        let mut merged: Vec<String> = self
            .excluded_remotes
            .iter()
            .chain(&policy.excluded_remotes)
            .map(|pattern| normalize_remote(pattern))
            .filter(|pattern| !pattern.is_empty())
            .collect();
        merged.sort();
        merged.dedup();
        Ok(merged)
    }

    /// Compile the `excluded_paths` globs into a single `GlobSet` matcher.
    /// Returns `None` when no rules are configured. Errors propagate so an
    /// invalid pattern fails loud — the user gets a startup error, not a
    /// silent half-applied filter.
    pub(crate) fn build_path_excluder(&self) -> Result<Option<GlobSet>> {
        if self.excluded_paths.is_empty() {
            return Ok(None);
        }
        let mut builder = GlobSetBuilder::new();
        for pat in &self.excluded_paths {
            let glob =
                Glob::new(pat).with_context(|| format!("invalid excluded_paths glob: {pat}"))?;
            builder.add(glob);
        }
        Ok(Some(builder.build()?))
    }
}

pub(crate) fn config_path() -> Result<PathBuf> {
    let dir = crate::dirs::config_dir()
        .ok_or_else(|| anyhow::anyhow!("cannot determine config directory"))?;
    Ok(dir.join("recall").join("config.json"))
}

pub(crate) fn team_policy_path() -> Result<PathBuf> {
    Ok(config_path()?.with_file_name("team-policy.json"))
}

fn normalize_remote(value: &str) -> String {
    let mut rest = value.trim().to_lowercase();
    let mut had_scheme = false;
    for scheme in ["git+ssh://", "https://", "http://", "ssh://", "git://"] {
        if let Some(stripped) = rest.strip_prefix(scheme) {
            rest = stripped.to_string();
            had_scheme = true;
            break;
        }
    }
    let authority_end = rest.find('/').unwrap_or(rest.len());
    if let Some(at) = rest[..authority_end].rfind('@') {
        rest = rest[at + 1..].to_string();
    }
    let authority_end = rest.find('/').unwrap_or(rest.len());
    if had_scheme {
        if let Some(colon) = rest[..authority_end].rfind(':')
            && !rest[colon + 1..authority_end].is_empty()
            && rest[colon + 1..authority_end].bytes().all(|byte| byte.is_ascii_digit())
        {
            rest.replace_range(colon..authority_end, "");
        }
    } else if let Some(colon) = rest[..authority_end].find(':') {
        rest.replace_range(colon..=colon, "/");
    }
    let mut rest = rest.trim_end_matches('/');
    rest = rest.strip_suffix("/*").unwrap_or(rest);
    rest = rest.trim_end_matches('/');
    rest = rest.strip_suffix(".git").unwrap_or(rest);
    rest.trim_end_matches('/').to_string()
}

pub(crate) fn is_remote_excluded(repo_remote: Option<&str>, patterns: &[String]) -> bool {
    let Some(remote) = repo_remote else {
        return false;
    };
    let remote = normalize_remote(remote);
    if remote.is_empty() {
        return false;
    }
    patterns.iter().any(|pattern| {
        let pattern = normalize_remote(pattern);
        !pattern.is_empty()
            && (remote == pattern
                || remote.strip_prefix(&pattern).is_some_and(|rest| rest.starts_with('/')))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_invalid_config_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, "{ invalid json").unwrap();

        let error = AppConfig::load_from(&path).unwrap_err();

        assert!(error.to_string().contains("failed to parse"), "{error:#}");
    }

    #[test]
    fn atomic_save_replaces_existing_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, "{}").unwrap();
        let mut config = AppConfig::default();
        config.disabled_sources.push("codex".to_string());

        config.save_to(&path).unwrap();

        let reloaded = AppConfig::load_from(&path).unwrap();
        assert_eq!(reloaded.disabled_sources, vec!["codex"]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn legacy_semantic_enabled_key_is_ignored_on_load_and_omitted_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"semantic_enabled":true,"sync_window":"week"}"#).unwrap();

        let config = AppConfig::load_from(&path).unwrap();
        assert_eq!(config.sync_window, SyncWindow::Week);

        config.save_to(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("semantic_enabled"), "{saved}");
        assert_eq!(AppConfig::load_from(&path).unwrap().sync_window, SyncWindow::Week);
    }

    #[test]
    fn remote_matching_handles_ports_and_git_plus_ssh() {
        let patterns = vec![
            "ssh://git@git.internal.example:2222/team/app.git".to_string(),
            "git+ssh://git@github.com/acme".to_string(),
        ];
        assert!(is_remote_excluded(Some("git.internal.example/team/app"), &patterns));
        assert!(is_remote_excluded(
            Some("ssh://git@git.internal.example:2222/team/app.git"),
            &patterns
        ));
        assert!(is_remote_excluded(Some("git+ssh://git@github.com/acme/api.git"), &patterns));
        assert!(is_remote_excluded(Some("github.com/acme/api"), &patterns));
        assert!(!is_remote_excluded(Some("github.com/acme-personal/api"), &patterns));
    }

    #[test]
    fn failed_atomic_save_preserves_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::create_dir(&path).unwrap();
        let marker = path.join("existing");
        std::fs::write(&marker, "keep").unwrap();

        let result = AppConfig::default().save_to(&path);

        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(marker).unwrap(), "keep");
    }

    #[test]
    fn remote_matching_normalizes_forms_and_respects_boundaries() {
        let patterns = vec!["github.com/acme".to_string()];
        for remote in [
            "git@github.com:acme/api.git",
            "https://github.com/acme/sub/repo",
            "ssh://git@GitHub.com/acme/api.git/",
            "github.com/acme",
        ] {
            assert!(is_remote_excluded(Some(remote), &patterns), "{remote}");
        }
        for remote in ["github.com/acme-personal/api", "git@github.com:other/acme.git"] {
            assert!(!is_remote_excluded(Some(remote), &patterns), "{remote}");
        }
        assert!(!is_remote_excluded(None, &patterns));
        assert!(!is_remote_excluded(Some("github.com/acme/api"), &[]));
        assert!(!is_remote_excluded(Some("github.com/acme/api"), &["".to_string()]));
        let scp = vec!["git@github.com:Acme/*".to_string()];
        assert!(is_remote_excluded(Some("https://github.com/acme/api.git"), &scp));
        let exact = vec!["https://github.com/acme/api.git".to_string()];
        assert!(is_remote_excluded(Some("git@github.com:acme/api"), &exact));
        assert!(!is_remote_excluded(Some("github.com/acme/api2"), &exact));
    }

    #[test]
    fn effective_remotes_merge_config_and_policy() {
        let dir = tempfile::tempdir().unwrap();
        let policy = dir.path().join("team-policy.json");
        let mut config = AppConfig::default();
        assert!(config.effective_excluded_remotes_with(&policy).unwrap().is_empty());

        config.excluded_remotes = vec!["https://GitHub.com/acme/".into(), "gitlab.com/b".into()];
        std::fs::write(&policy, r#"{"excluded_remotes":["git@github.com:acme.git","a.io/x/*"]}"#)
            .unwrap();
        assert_eq!(
            config.effective_excluded_remotes_with(&policy).unwrap(),
            vec!["a.io/x", "github.com/acme", "gitlab.com/b"]
        );
    }

    #[test]
    fn invalid_team_policy_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let policy = dir.path().join("team-policy.json");
        std::fs::write(&policy, "{ invalid").unwrap();

        let error = AppConfig::default().effective_excluded_remotes_with(&policy).unwrap_err();

        assert!(error.to_string().contains("failed to parse"), "{error:#}");
    }
}
