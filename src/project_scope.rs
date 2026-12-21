use std::path::Path;

use crate::db::search::RepoFilter;
use crate::repo_identity::{GitProbe, RepoIdentity, normalize_remote_url, normalize_slug};

mod groups;
pub(crate) use groups::{
    GroupMember, ProjectGroup, expand_scope_with_groups, parse_project_groups, validate_group_name,
};

const GLOBAL_KEYWORDS: [&str; 2] = ["all", "global"];

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectScope {
    Global,
    Directory(String),
    Repository { filter: RepoFilter, local_root: Option<String> },
    Group { name: String, display: String, members: Vec<GroupMember>, raw_members: Vec<String> },
}

impl ProjectScope {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            ProjectScope::Global => "global",
            ProjectScope::Directory(_) => "directory",
            ProjectScope::Repository { .. } => "repository",
            ProjectScope::Group { .. } => "group",
        }
    }

    pub(crate) fn envelope(&self) -> serde_json::Value {
        if let Self::Group { name, display, raw_members, .. } = self {
            return serde_json::json!({
                "kind": "group",
                "value": display,
                "repository": serde_json::Value::Null,
                "directory": serde_json::Value::Null,
                "group": {
                    "name": name,
                    "members": raw_members,
                },
            });
        }
        let (repository, directory) = match self {
            Self::Global | Self::Group { .. } => (None, None),
            Self::Directory(directory) => (None, Some(directory.as_str())),
            Self::Repository { filter, local_root } => {
                let identity = match filter {
                    RepoFilter::Remote(remote) => {
                        remote.split_once('/').map(|(_, slug)| RepoIdentity {
                            remote: remote.clone(),
                            slug: slug.to_string(),
                            name: slug.rsplit('/').next().unwrap_or(slug).to_string(),
                        })
                    }
                    _ => None,
                };
                (identity, local_root.as_deref())
            }
        };
        serde_json::json!({
            "kind": self.kind(),
            "value": self.value(),
            "repository": repository.map(|identity| serde_json::json!({
                "remote": identity.remote, "slug": identity.slug, "name": identity.name,
            })),
            "directory": directory,
        })
    }

    pub(crate) fn value(&self) -> Option<&str> {
        match self {
            ProjectScope::Global => None,
            ProjectScope::Directory(directory) => Some(directory),
            ProjectScope::Repository { filter, .. } => Some(filter.column_and_value().1),
            ProjectScope::Group { display, .. } => Some(display),
        }
    }

    pub(crate) fn matches(&self, session: SessionScopeFields<'_>) -> bool {
        match self {
            ProjectScope::Global => true,
            ProjectScope::Directory(directory) => session.is_under(directory),
            ProjectScope::Repository { filter, local_root } => {
                let identity_matches = match filter {
                    RepoFilter::Remote(remote) => session.repo_remote == Some(remote.as_str()),
                    RepoFilter::Slug(slug) => session.repo_slug == Some(slug.as_str()),
                    RepoFilter::Name(name) => session.repo_name == Some(name.as_str()),
                };
                identity_matches || local_root.as_deref().is_some_and(|root| session.is_under(root))
            }
            ProjectScope::Group { members, .. } => {
                members.iter().any(|member| member.matches(session))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SessionScopeFields<'a> {
    pub(crate) directory: Option<&'a str>,
    pub(crate) repo_remote: Option<&'a str>,
    pub(crate) repo_slug: Option<&'a str>,
    pub(crate) repo_name: Option<&'a str>,
}

impl<'a> SessionScopeFields<'a> {
    pub(crate) fn new(directory: Option<&'a str>, identity: Option<&'a RepoIdentity>) -> Self {
        Self {
            directory,
            repo_remote: identity.map(|identity| identity.remote.as_str()),
            repo_slug: identity.map(|identity| identity.slug.as_str()),
            repo_name: identity.map(|identity| identity.name.as_str()),
        }
    }

    pub(super) fn is_under(&self, root: &str) -> bool {
        let Some(directory) = self.directory else {
            return false;
        };
        let root = root.strip_suffix(['/', '\\']).unwrap_or(root);
        directory == root
            || directory
                .strip_prefix(root)
                .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScopeResolution {
    pub(crate) scope: ProjectScope,
    pub(crate) inferred: bool,
    pub(crate) ambiguous_groups: Vec<String>,
}

impl ScopeResolution {
    pub(crate) fn announce(self) -> ProjectScope {
        if let (true, Some(value)) = (self.inferred, self.scope.value()) {
            if !self.ambiguous_groups.is_empty() {
                let choices = self
                    .ambiguous_groups
                    .iter()
                    .map(|name| format!("@{name}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                eprintln!(
                    "scope: {value} (matches multiple groups: {choices}; pass --project @<group> or --project all)"
                );
            } else if matches!(self.scope, ProjectScope::Group { .. }) {
                eprintln!(
                    "scope: {value} (pass --project . for this repo only, --project all for every project)"
                );
            } else {
                eprintln!("scope: {value} (pass --project all for every project)");
            }
        }
        self.scope
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SelectorForm {
    Global,
    Group(String),
    Directory,
    Repository(RepoIdentity),
    Slug(String),
    IndexedName,
}

pub(crate) fn classify_selector(value: &str) -> SelectorForm {
    let value = value.trim();
    if GLOBAL_KEYWORDS.iter().any(|keyword| value.eq_ignore_ascii_case(keyword)) {
        return SelectorForm::Global;
    }
    if let Some(group) = value.strip_prefix('@') {
        return SelectorForm::Group(group.trim().to_ascii_lowercase());
    }
    if looks_like_path(value) || Path::new(value).is_dir() {
        return SelectorForm::Directory;
    }
    if let Some(identity) = normalize_remote_url(value) {
        return SelectorForm::Repository(identity);
    }
    match normalize_slug(value) {
        Some(slug) => SelectorForm::Slug(slug),
        None => SelectorForm::IndexedName,
    }
}

pub(crate) fn auto_scope_for_dir(dir: &Path) -> anyhow::Result<ProjectScope> {
    scope_for_dir(dir, GitProbe::Optional)
}

fn scope_for_dir(dir: &Path, probe: GitProbe) -> anyhow::Result<ProjectScope> {
    let Some(dir) = dir.to_str() else {
        return Ok(ProjectScope::Global);
    };
    let Some(toplevel) = probe.toplevel(dir)? else {
        return Ok(ProjectScope::Global);
    };
    Ok(match probe.origin_identity(&toplevel)? {
        Some(identity) => ProjectScope::Repository {
            filter: RepoFilter::Remote(identity.remote),
            local_root: Some(toplevel),
        },
        None => ProjectScope::Directory(toplevel),
    })
}

pub(crate) fn try_info_scope() -> anyhow::Result<ProjectScope> {
    scope_for_dir(&std::env::current_dir()?, GitProbe::Required)
}

pub(crate) fn try_auto_scope() -> anyhow::Result<ProjectScope> {
    match std::env::current_dir() {
        Ok(dir) => auto_scope_for_dir(&dir),
        Err(_) => Ok(ProjectScope::Global),
    }
}

pub(crate) fn auto_scope() -> ProjectScope {
    try_auto_scope().unwrap_or_else(|error| {
        eprintln!("Cannot infer project scope: {error}");
        ProjectScope::Global
    })
}

pub(crate) fn auto_scope_for_groups(groups: &[ProjectGroup]) -> ProjectScope {
    let base = auto_scope();
    expand_scope_with_groups(base, groups).scope
}

fn looks_like_path(value: &str) -> bool {
    value.starts_with('/') || value.starts_with('.') || value.starts_with('~')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn temp_dir(prefix: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn git_init(root: &Path, origin: Option<&str>) {
        Command::new("git").arg("init").current_dir(root).output().unwrap();
        if let Some(origin) = origin {
            Command::new("git")
                .args(["remote", "add", "origin", origin])
                .current_dir(root)
                .output()
                .unwrap();
        }
    }

    #[test]
    fn path_shape_stays_a_directory_boundary() {
        for value in ["/abs/path", "./rel", "../up", "~/home"] {
            assert_eq!(classify_selector(value), SelectorForm::Directory, "{value}");
        }
    }

    #[test]
    fn remote_urls_and_slugs_are_repository_forms() {
        assert_eq!(
            classify_selector("git@github.com:samzong/Recall.git"),
            SelectorForm::Repository(RepoIdentity {
                remote: "github.com/samzong/Recall".to_string(),
                slug: "samzong/Recall".to_string(),
                name: "Recall".to_string(),
            })
        );
        assert_eq!(
            classify_selector("samzong/Recall"),
            SelectorForm::Slug("samzong/Recall".to_string())
        );
        assert_eq!(
            classify_selector("group/subgroup/app"),
            SelectorForm::Slug("group/subgroup/app".to_string())
        );
        assert_eq!(classify_selector("Recall"), SelectorForm::IndexedName);
    }

    #[test]
    fn auto_scope_uses_repo_identity_from_nested_directory() {
        let root = temp_dir("recall-scope-repo");
        let nested = root.join("a").join("b");
        std::fs::create_dir_all(&nested).unwrap();
        git_init(&root, Some("git@github.com:samzong/Recall.git"));

        let scope = auto_scope_for_dir(&nested).unwrap();

        let root_name = root.file_name().unwrap().to_str().unwrap().to_string();
        match scope {
            ProjectScope::Repository { filter, local_root } => {
                assert_eq!(filter, RepoFilter::Remote("github.com/samzong/Recall".to_string()));
                assert!(local_root.is_some_and(|path| path.ends_with(&root_name)));
            }
            other => panic!("expected repository scope, got {other:?}"),
        }

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auto_scope_degrades_to_directory_without_resolvable_origin() {
        let root = temp_dir("recall-scope-noorigin");
        git_init(&root, None);

        let scope = auto_scope_for_dir(&root).unwrap();

        match scope {
            ProjectScope::Directory(directory) => {
                assert!(directory.ends_with(root.file_name().unwrap().to_str().unwrap()));
            }
            other => panic!("expected directory scope, got {other:?}"),
        }

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auto_scope_is_global_outside_git() {
        let root = temp_dir("recall-scope-nongit");

        assert_eq!(auto_scope_for_dir(&root).unwrap(), ProjectScope::Global);

        std::fs::remove_dir_all(root).unwrap();
    }
}
