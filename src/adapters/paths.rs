use std::path::{Path, PathBuf};

const VSCODE_HOSTS: &[&str] = &[
    "Code",
    "Code - Insiders",
    "Cursor",
    "VSCodium",
    "VSCodium - Insiders",
    "Windsurf",
    "Code - OSS",
];

pub(super) fn expand_path(path: &str, home: &Path, cwd: &Path) -> PathBuf {
    if path == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return home.join(rest);
    }
    #[cfg(windows)]
    if let Some(rest) = path.strip_prefix("~\\") {
        return home.join(rest);
    }
    cwd.join(path)
}

pub(crate) fn resolve_home_dir(
    relative: &str,
    missing_message: &str,
) -> anyhow::Result<Option<PathBuf>> {
    let home = crate::dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let dir = home.join(relative);
    if !dir.exists() {
        tracing::debug!("{missing_message}");
        return Ok(None);
    }
    Ok(Some(dir))
}

pub(super) fn xdg_database(app: &str, override_key: &str) -> Option<PathBuf> {
    database_path(
        app,
        std::env::var(override_key).ok().as_deref(),
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        &crate::dirs::home_dir()?,
    )
}

fn database_path(
    app: &str,
    database: Option<&str>,
    xdg: Option<&str>,
    home: &Path,
) -> Option<PathBuf> {
    let root = xdg
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(|| home.join(".local/share"), PathBuf::from)
        .join(app);
    let path = match database.map(str::trim).filter(|value| !value.is_empty()) {
        Some(":memory:") => return None,
        Some(raw) => root.join(raw),
        None => root.join(format!("{app}.db")),
    };
    path.exists().then_some(path)
}

pub(crate) fn env_path_dir(name: &str) -> Option<PathBuf> {
    let raw = std::env::var(name).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    expand_user_path(trimmed)
}

fn expand_user_path(raw: &str) -> Option<PathBuf> {
    if raw == "~" {
        return crate::dirs::home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return crate::dirs::home_dir().map(|home| home.join(rest));
    }
    Some(PathBuf::from(raw))
}

pub(crate) fn resolve_env_or_home_dir(
    envs: &[(&str, &str)],
    home_rel: &str,
    missing_message: &str,
) -> anyhow::Result<Option<PathBuf>> {
    for &(var, subpath) in envs {
        if let Some(base) = env_path_dir(var) {
            let dir = join_optional(base, subpath);
            if dir.is_dir() {
                return Ok(Some(dir));
            }
            tracing::debug!("{var} not found, {missing_message}");
            return Ok(None);
        }
    }
    resolve_home_dir(home_rel, missing_message)
}

pub(crate) fn env_or_home_subdir(
    envs: &[&str],
    home_rels: &[&str],
    subpath: &str,
) -> Option<PathBuf> {
    for &var in envs {
        if let Some(base) = env_path_dir(var) {
            return existing_dir(join_optional(base, subpath));
        }
    }
    let home = crate::dirs::home_dir()?;
    home_rels.iter().find_map(|rel| existing_dir(join_optional(home.join(rel), subpath)))
}

pub(crate) fn xdg_data_subdir(subpath: &str) -> Option<PathBuf> {
    xdg_data_subdir_from(std::env::var_os("XDG_DATA_HOME"), crate::dirs::home_dir(), subpath)
}

fn xdg_data_subdir_from(
    xdg: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
    subpath: &str,
) -> Option<PathBuf> {
    let base = xdg
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/share")))?;
    existing_dir(base.join(subpath))
}

fn join_optional(base: PathBuf, subpath: &str) -> PathBuf {
    if subpath.is_empty() { base } else { base.join(subpath) }
}

pub(crate) fn existing_dir(path: PathBuf) -> Option<PathBuf> {
    path.is_dir().then_some(path)
}

pub(crate) fn file_uri_to_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest)?;
    if cfg!(windows)
        && let Some(drive) = decoded.strip_prefix('/')
        && drive.len() >= 2
        && drive.as_bytes()[1] == b':'
    {
        return Some(drive.to_string());
    }
    Some(decoded)
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let hi = from_hex(bytes[index + 1])?;
            let lo = from_hex(bytes[index + 2])?;
            out.push((hi << 4) | lo);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn vscode_extension_task_dirs(extension_id: &str) -> Vec<PathBuf> {
    vscode_extension_task_dirs_from(crate::dirs::config_dir(), extension_id)
}

pub(crate) fn vscode_extension_storage_dirs_from(
    config_dir: Option<PathBuf>,
    extension_id: &str,
) -> Vec<PathBuf> {
    let Some(config_dir) = config_dir else {
        return Vec::new();
    };
    VSCODE_HOSTS
        .iter()
        .map(|host| config_dir.join(host).join("User").join("globalStorage").join(extension_id))
        .filter(|path| path.is_dir())
        .collect()
}

pub(crate) fn vscode_extension_task_dirs_from(
    config_dir: Option<PathBuf>,
    extension_id: &str,
) -> Vec<PathBuf> {
    vscode_extension_storage_dirs_from(config_dir, extension_id)
        .into_iter()
        .map(|dir| dir.join("tasks"))
        .filter(|path| path.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write_tasks_dir(config: &std::path::Path, host: &str, extension_id: &str) -> PathBuf {
        let tasks =
            config.join(host).join("User").join("globalStorage").join(extension_id).join("tasks");
        fs::create_dir_all(&tasks).unwrap();
        tasks
    }

    #[test]
    fn collects_only_existing_host_task_dirs() {
        let root = tempfile::tempdir().unwrap();
        let cursor = write_tasks_dir(root.path(), "Cursor", "saoudrizwan.claude-dev");
        let code = write_tasks_dir(root.path(), "Code", "saoudrizwan.claude-dev");
        write_tasks_dir(root.path(), "Code", "rooveterinaryinc.roo-cline");
        fs::create_dir_all(
            root.path()
                .join("VSCodium")
                .join("User")
                .join("globalStorage")
                .join("saoudrizwan.claude-dev"),
        )
        .unwrap();

        let dirs = vscode_extension_task_dirs_from(
            Some(root.path().to_path_buf()),
            "saoudrizwan.claude-dev",
        );
        assert_eq!(dirs, vec![code, cursor]);
    }

    #[test]
    fn roo_extension_id_is_independent() {
        let root = tempfile::tempdir().unwrap();
        let roo = write_tasks_dir(root.path(), "Code", "rooveterinaryinc.roo-cline");
        write_tasks_dir(root.path(), "Code", "saoudrizwan.claude-dev");
        let dirs = vscode_extension_task_dirs_from(
            Some(root.path().to_path_buf()),
            "rooveterinaryinc.roo-cline",
        );
        assert_eq!(dirs, vec![roo]);
    }

    #[test]
    fn linux_style_code_oss_is_included() {
        let root = tempfile::tempdir().unwrap();
        let oss = write_tasks_dir(root.path(), "Code - OSS", "saoudrizwan.claude-dev");
        let dirs = vscode_extension_task_dirs_from(
            Some(root.path().to_path_buf()),
            "saoudrizwan.claude-dev",
        );
        assert_eq!(dirs, vec![oss]);
    }

    #[test]
    fn expand_user_path_handles_home_and_absolute() {
        assert!(expand_user_path("~/.qwen").unwrap().ends_with(".qwen"));
        assert_eq!(expand_user_path("/tmp/qwen").unwrap(), PathBuf::from("/tmp/qwen"));
        assert_eq!(expand_user_path("~").unwrap(), crate::dirs::home_dir().unwrap());
    }

    #[test]
    fn xdg_database_paths_respect_overrides() {
        for app in ["kilo", "mimocode"] {
            let root = tempfile::tempdir().unwrap();
            let home = root.path();
            let xdg = home.join("xdg-data");
            let default = home.join(".local/share").join(app).join(format!("{app}.db"));
            let custom = home.join("custom.db");
            assert_eq!(database_path(app, None, None, home), None);
            for (database, data_home, expected) in [
                (None, None, default),
                (None, xdg.to_str(), xdg.join(app).join(format!("{app}.db"))),
                (custom.to_str(), None, custom.clone()),
                (Some("alt.db"), xdg.to_str(), xdg.join(app).join("alt.db")),
            ] {
                std::fs::create_dir_all(expected.parent().unwrap()).unwrap();
                std::fs::write(&expected, []).unwrap();
                assert_eq!(database_path(app, database, data_home, home), Some(expected));
            }
            assert_eq!(database_path(app, Some(":memory:"), None, home), None);
        }
    }

    #[test]
    fn xdg_data_subdir_prefers_absolute_xdg_and_falls_back_to_home() {
        let root = tempfile::tempdir().unwrap();
        let xdg = root.path().join("xdg");
        let home = root.path().join("home");
        let xdg_sub = xdg.join("muse/sessions");
        let home_sub = home.join(".local/share/muse/sessions");
        fs::create_dir_all(&xdg_sub).unwrap();
        fs::create_dir_all(&home_sub).unwrap();
        assert_eq!(
            xdg_data_subdir_from(
                Some(xdg.as_os_str().to_owned()),
                Some(home.clone()),
                "muse/sessions",
            ),
            Some(xdg_sub),
        );
        assert_eq!(
            xdg_data_subdir_from(
                Some(std::ffi::OsString::from("relative/path")),
                Some(home.clone()),
                "muse/sessions",
            ),
            Some(home_sub.clone()),
        );
        assert_eq!(xdg_data_subdir_from(None, Some(home), "muse/sessions"), Some(home_sub));
    }
}
