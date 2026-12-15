use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitStatus};

use anyhow::{Context, Result};

use super::{
    extension_root, installed_binary_path, installed_path, is_executable_file,
    load_installed_state, managed_binary_path, validate_extension_name,
};

pub(crate) fn run_managed_subcommand(
    ext_name: &str,
    subcommand: &str,
    args: &[OsString],
) -> Result<Option<ExitStatus>> {
    let root = extension_root()?;
    run_managed_subcommand_with_root(ext_name, subcommand, args, &root)
}

pub(super) fn run_managed_subcommand_with_root(
    ext_name: &str,
    subcommand: &str,
    args: &[OsString],
    root: &Path,
) -> Result<Option<ExitStatus>> {
    validate_extension_name(ext_name)?;
    let path = if installed_path(root).exists() {
        let state = load_installed_state(root)?;
        let Some(recorded) = state.extensions.get(ext_name) else {
            return Ok(None);
        };
        installed_binary_path(root, ext_name, &recorded.version)
    } else {
        managed_binary_path(root, ext_name)
    };
    if !is_executable_file(&path) {
        return Ok(None);
    }
    let mut command = Command::new(&path);
    command.arg(subcommand).args(args);
    command.env("RECALL_BIN", std::env::current_exe()?);
    let status = command.status().with_context(|| format!("failed to run {}", path.display()))?;
    Ok(Some(status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extension::{
        InstalledExtension, InstalledState, run_remove_with_root, save_installed_state,
    };
    use std::collections::BTreeMap;
    use std::fs;

    #[cfg(unix)]
    fn write_executable(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn missing_extension_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let result = run_managed_subcommand_with_root("delete", "delete", &[], dir.path()).unwrap();
        assert!(result.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn managed_subcommand_overrides_recall_bin_propagates_exit_and_respects_remove() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let output = root.join("captured.txt");
        let pkg_bin = installed_binary_path(root, "delete", "0.1.0");
        let bin_mirror = managed_binary_path(root, "delete");
        let script = r#"#!/bin/sh
printf "%s|%s|%s" "$RECALL_BIN" "$1" "$2" > "$3"
if [ "$2" = "fail-42" ]; then
  exit 42
fi
"#;
        write_executable(&pkg_bin, script);
        write_executable(&bin_mirror, script);

        let mut extensions = BTreeMap::new();
        extensions.insert(
            "delete".to_string(),
            InstalledExtension {
                version: "0.1.0".to_string(),
                description: "Delete extension".to_string(),
            },
        );
        save_installed_state(root, &InstalledState { schema: 1, extensions }).unwrap();

        let prev = std::env::var_os("RECALL_BIN");
        unsafe {
            std::env::set_var("RECALL_BIN", "/nonexistent/recall");
        }
        let status = run_managed_subcommand_with_root(
            "delete",
            "delete",
            &[OsString::from("--id"), output.as_os_str().to_os_string()],
            root,
        )
        .unwrap()
        .expect("installed extension runs");
        let fail_status = run_managed_subcommand_with_root(
            "delete",
            "trash",
            &[OsString::from("fail-42"), output.as_os_str().to_os_string()],
            root,
        )
        .unwrap()
        .expect("installed extension runs");
        unsafe {
            match prev {
                Some(value) => std::env::set_var("RECALL_BIN", value),
                None => std::env::remove_var("RECALL_BIN"),
            }
        }

        assert!(status.success());
        assert_eq!(fail_status.code(), Some(42));
        let recorded = fs::read_to_string(&output).unwrap();
        let current_exe = std::env::current_exe().unwrap();
        assert_eq!(recorded, format!("{}|trash|fail-42", current_exe.display()));

        run_remove_with_root("delete", root).unwrap();
        write_executable(&bin_mirror, "#!/bin/sh\nexit 0\n");
        let after_remove = run_managed_subcommand_with_root("delete", "delete", &[], root).unwrap();
        assert!(after_remove.is_none());
    }
}
