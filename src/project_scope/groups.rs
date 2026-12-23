use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, bail, ensure};

use super::{GLOBAL_KEYWORDS, ProjectScope, ScopeResolution, SessionScopeFields};
use crate::db::search::RepoFilter;
use crate::repo_identity::{RepoIdentity, normalize_remote_url, normalize_slug};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(crate) enum GroupMember {
    Directory(String),
    Repository(RepoFilter),
    OrgPrefix { host: Option<String>, org: String },
}

impl GroupMember {
    pub(crate) fn matches(&self, session: SessionScopeFields<'_>) -> bool {
        match self {
            Self::Directory(directory) => session.is_under(directory),
            Self::Repository(filter) => match filter {
                RepoFilter::Remote(remote) => session.repo_remote == Some(remote.as_str()),
                RepoFilter::Slug(slug) => session.repo_slug == Some(slug.as_str()),
                RepoFilter::Name(name) => session.repo_name == Some(name.as_str()),
            },
            Self::OrgPrefix { host: Some(host), org } => {
                let prefix = format!("{host}/{org}/");
                session
                    .repo_remote
                    .is_some_and(|remote| remote.to_ascii_lowercase().starts_with(&prefix))
            }
            Self::OrgPrefix { host: None, org } => {
                let prefix = format!("{org}/");
                session.repo_slug.is_some_and(|slug| slug.to_ascii_lowercase().starts_with(&prefix))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectGroup {
    pub(crate) name: String,
    pub(crate) members: Vec<GroupMember>,
    pub(crate) raw_members: Vec<String>,
}

impl ProjectGroup {
    pub(crate) fn into_scope(self) -> ProjectScope {
        let display = format!("@{}", self.name);
        ProjectScope::Group {
            name: self.name,
            display,
            members: self.members,
            raw_members: self.raw_members,
        }
    }

    pub(crate) fn to_scope(&self) -> ProjectScope {
        self.clone().into_scope()
    }

    pub(crate) fn matches(&self, session: SessionScopeFields<'_>) -> bool {
        self.members.iter().any(|member| member.matches(session))
    }
}

pub(crate) fn validate_group_name(name: &str) -> Result<String> {
    let normalized = name.trim().to_ascii_lowercase();
    ensure!(!normalized.is_empty(), "project group name cannot be empty");
    ensure!(
        !GLOBAL_KEYWORDS.contains(&normalized.as_str()),
        "project group name '{normalized}' is reserved"
    );
    let mut chars = normalized.chars();
    let first_ok = chars.next().is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit());
    let rest_ok =
        chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_');
    ensure!(
        first_ok && rest_ok,
        "invalid project group name '{name}'; use letters, digits, '-' or '_'"
    );
    Ok(normalized)
}

pub(crate) fn parse_project_groups(
    raw: &BTreeMap<String, Vec<String>>,
) -> Result<Vec<ProjectGroup>> {
    let mut seen = HashSet::new();
    let mut groups = Vec::with_capacity(raw.len());
    for (raw_name, entries) in raw {
        let name = validate_group_name(raw_name)?;
        ensure!(seen.insert(name.clone()), "duplicate project group name '{name}'");
        ensure!(!entries.is_empty(), "project group '{name}' must contain at least one member");
        let mut members = Vec::with_capacity(entries.len());
        let mut raw_members = Vec::with_capacity(entries.len());
        for entry in entries {
            let trimmed = entry.trim();
            members.push(parse_group_member(trimmed)?);
            raw_members.push(trimmed.to_string());
        }
        groups.push(ProjectGroup { name, members, raw_members });
    }
    groups.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(groups)
}

pub(crate) fn parse_group_member(raw: &str) -> Result<GroupMember> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "project group member cannot be empty");
    ensure!(
        !trimmed.starts_with('.'),
        "relative path '{raw}' is not allowed in project_groups; use an absolute path or '~/'"
    );
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = crate::dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("cannot determine home directory"))?;
        let rest = trimmed.strip_prefix('~').unwrap_or("");
        let path = crate::db::project_store::join_lexical_segments(&home, rest);
        return Ok(GroupMember::Directory(path));
    }
    if trimmed.starts_with('/')
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && matches!(trimmed.as_bytes()[2], b'/' | b'\\'))
    {
        let root = trimmed.strip_suffix(['/', '\\']).unwrap_or(trimmed);
        return Ok(GroupMember::Directory(root.to_string()));
    }
    if let Some(repo_name) = trimmed.strip_prefix("*/") {
        let repo_name = repo_name.trim().trim_end_matches(".git");
        ensure!(
            !repo_name.is_empty() && !repo_name.contains(['/', '\\', '*']),
            "invalid repository name pattern '{raw}'"
        );
        return Ok(GroupMember::Repository(RepoFilter::Name(repo_name.to_string())));
    }
    if let Some(prefix) = trimmed.strip_suffix("/*") {
        return parse_org_prefix(prefix, raw);
    }
    ensure!(
        !trimmed.contains('*'),
        "unsupported wildcard pattern '{raw}'; use 'org/*', 'host/org/*', or '*/repo'"
    );
    if let Some(identity) = normalize_remote_url(trimmed) {
        return Ok(GroupMember::Repository(RepoFilter::Remote(identity.remote)));
    }
    if let Some(slug) = normalize_slug(trimmed) {
        return Ok(GroupMember::Repository(RepoFilter::Slug(slug)));
    }
    bail!(
        "invalid project group member '{raw}'; use owner/repo, org/*, */repo, a remote URL, or an absolute path"
    )
}

fn parse_org_prefix(prefix: &str, raw: &str) -> Result<GroupMember> {
    let mut rest = prefix.trim().to_ascii_lowercase();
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
    let rest = rest.trim_matches('/');
    ensure!(!rest.is_empty() && !rest.contains('*'), "invalid org pattern '{raw}'");
    if let Some((host, org)) = rest.split_once('/') {
        ensure!(
            !host.is_empty() && !org.is_empty() && (host == "localhost" || host.contains('.')),
            "invalid host/org pattern '{raw}'"
        );
        return Ok(GroupMember::OrgPrefix { host: Some(host.to_string()), org: org.to_string() });
    }
    Ok(GroupMember::OrgPrefix { host: None, org: rest.to_string() })
}

pub(crate) fn expand_scope_with_groups(
    base: ProjectScope,
    groups: &[ProjectGroup],
) -> ScopeResolution {
    if groups.is_empty() || matches!(base, ProjectScope::Global | ProjectScope::Group { .. }) {
        return ScopeResolution { scope: base, inferred: true, ambiguous_groups: Vec::new() };
    }
    let (directory, identity) = match &base {
        ProjectScope::Directory(dir) => (Some(dir.as_str()), None),
        ProjectScope::Repository { filter, local_root } => {
            let identity = match filter {
                RepoFilter::Remote(remote) => {
                    remote.split_once('/').map(|(_, slug)| RepoIdentity {
                        remote: remote.clone(),
                        slug: slug.to_string(),
                        name: slug.rsplit('/').next().unwrap_or(slug).to_string(),
                    })
                }
                RepoFilter::Slug(slug) => Some(RepoIdentity {
                    remote: String::new(),
                    slug: slug.clone(),
                    name: slug.rsplit('/').next().unwrap_or(slug).to_string(),
                }),
                RepoFilter::Name(name) => Some(RepoIdentity {
                    remote: String::new(),
                    slug: String::new(),
                    name: name.clone(),
                }),
            };
            (local_root.as_deref(), identity)
        }
        ProjectScope::Global | ProjectScope::Group { .. } => {
            return ScopeResolution { scope: base, inferred: true, ambiguous_groups: Vec::new() };
        }
    };
    let fields = SessionScopeFields {
        directory,
        repo_remote: identity.as_ref().map(|id| id.remote.as_str()).filter(|s| !s.is_empty()),
        repo_slug: identity.as_ref().map(|id| id.slug.as_str()).filter(|s| !s.is_empty()),
        repo_name: identity.as_ref().map(|id| id.name.as_str()).filter(|s| !s.is_empty()),
    };
    let matched: Vec<&ProjectGroup> = groups.iter().filter(|group| group.matches(fields)).collect();
    match matched.as_slice() {
        [only] => {
            let mut scope = only.to_scope();
            if let (Some(root), ProjectScope::Group { members, .. }) = (directory, &mut scope) {
                let fallback = GroupMember::Directory(
                    root.strip_suffix(['/', '\\']).unwrap_or(root).to_string(),
                );
                if !members.contains(&fallback) {
                    members.push(fallback);
                }
            }
            ScopeResolution { scope, inferred: true, ambiguous_groups: Vec::new() }
        }
        [] => ScopeResolution { scope: base, inferred: true, ambiguous_groups: Vec::new() },
        many => ScopeResolution {
            scope: base,
            inferred: true,
            ambiguous_groups: many.iter().map(|group| group.name.clone()).collect(),
        },
    }
}
