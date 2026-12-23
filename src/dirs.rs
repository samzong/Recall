use std::path::PathBuf;

pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::home_dir()
}

#[cfg(target_os = "macos")]
pub(crate) fn cache_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join("Library/Caches"))
}

#[cfg(target_os = "macos")]
pub(crate) fn config_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join("Library/Application Support"))
}

#[cfg(target_os = "macos")]
pub(crate) fn data_dir() -> Option<PathBuf> {
    config_dir()
}

#[cfg(target_os = "macos")]
pub(crate) fn data_local_dir() -> Option<PathBuf> {
    config_dir()
}

#[cfg(target_os = "windows")]
pub(crate) fn cache_dir() -> Option<PathBuf> {
    data_local_dir()
}

#[cfg(target_os = "windows")]
pub(crate) fn config_dir() -> Option<PathBuf> {
    env_or_home("APPDATA", &["AppData", "Roaming"])
}

#[cfg(target_os = "windows")]
pub(crate) fn data_dir() -> Option<PathBuf> {
    config_dir()
}

#[cfg(target_os = "windows")]
pub(crate) fn data_local_dir() -> Option<PathBuf> {
    env_or_home("LOCALAPPDATA", &["AppData", "Local"])
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn cache_dir() -> Option<PathBuf> {
    env_or_home("XDG_CACHE_HOME", &[".cache"])
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn config_dir() -> Option<PathBuf> {
    env_or_home("XDG_CONFIG_HOME", &[".config"])
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn data_dir() -> Option<PathBuf> {
    env_or_home("XDG_DATA_HOME", &[".local", "share"])
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn data_local_dir() -> Option<PathBuf> {
    data_dir()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn state_dir() -> Option<PathBuf> {
    env_or_home("XDG_STATE_HOME", &[".local", "state"])
}

#[cfg(any(not(target_os = "macos"), test))]
fn resolve_env_or_home(
    env_value: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
    fallback_segments: &[&str],
) -> Option<PathBuf> {
    if let Some(value) = env_value {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return Some(path);
        }
    }
    let mut path = home?;
    for segment in fallback_segments {
        path.push(segment);
    }
    Some(path)
}

#[cfg(not(target_os = "macos"))]
fn env_or_home(key: &str, fallback_segments: &[&str]) -> Option<PathBuf> {
    resolve_env_or_home(std::env::var_os(key), home_dir(), fallback_segments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn resolve_env_or_home_prefers_absolute_env_override() {
        let temp = tempfile::tempdir().unwrap();
        let override_dir = temp.path().join("custom");
        let home = temp.path().join("home");
        let resolved = resolve_env_or_home(
            Some(override_dir.clone().into_os_string()),
            Some(home),
            &[".config"],
        );
        assert_eq!(resolved, Some(override_dir));
    }

    #[test]
    fn resolve_env_or_home_ignores_relative_and_empty_env_values() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        assert_eq!(
            resolve_env_or_home(Some(OsString::from("")), Some(home.clone()), &[".local", "share"]),
            Some(home.join(".local").join("share"))
        );
        assert_eq!(
            resolve_env_or_home(
                Some(OsString::from("relative/path")),
                Some(home.clone()),
                &[".local", "state"]
            ),
            Some(home.join(".local").join("state"))
        );
        assert_eq!(resolve_env_or_home(None, None, &[".cache"]), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_directories_match_library_layout() {
        let home = home_dir().unwrap();
        assert_eq!(config_dir(), Some(home.join("Library/Application Support")));
        assert_eq!(data_dir(), Some(home.join("Library/Application Support")));
        assert_eq!(data_local_dir(), Some(home.join("Library/Application Support")));
        assert_eq!(cache_dir(), Some(home.join("Library/Caches")));
    }
}
