use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};

use anyhow::{Context, Result};

use super::{
    extension_root, installed_binary_path, is_executable_file, load_installed_state,
    validate_extension_name,
};

pub(crate) fn has_managed_extension(ext_name: &str) -> bool {
    extension_root()
        .ok()
        .and_then(|root| resolve_managed_binary(ext_name, &root).ok().flatten())
        .is_some()
}

pub(crate) fn run_managed_subcommand(
    ext_name: &str,
    subcommand: &str,
    args: &[OsString],
) -> Result<Option<ExitStatus>> {
    let root = extension_root()?;
    run_managed_subcommand_with_root(ext_name, subcommand, args, &root)
}

pub(crate) fn run_managed_subcommand_output(
    ext_name: &str,
    subcommand: &str,
    args: &[OsString],
) -> Result<Option<Output>> {
    let root = extension_root()?;
    run_managed_subcommand_output_with_root(ext_name, subcommand, args, &root)
}

fn resolve_managed_binary(ext_name: &str, root: &Path) -> Result<Option<PathBuf>> {
    validate_extension_name(ext_name)?;
    let state = load_installed_state(root)?;
    let Some(recorded) = state.extensions.get(ext_name) else {
        return Ok(None);
    };
    let path = installed_binary_path(root, ext_name, &recorded.version);
    if !is_executable_file(&path) {
        return Ok(None);
    }
    Ok(Some(path))
}

fn build_managed_command(path: &Path, subcommand: &str, args: &[OsString]) -> Result<Command> {
    let mut command = Command::new(path);
    command.env_remove("RECALL_SERVICE_VERSION").env_remove("RECALL_SERVICE_DIR");
    command.arg(subcommand).args(args);
    command.env("RECALL_BIN", std::env::current_exe()?);
    Ok(command)
}

fn run_managed_subcommand_with_root(
    ext_name: &str,
    subcommand: &str,
    args: &[OsString],
    root: &Path,
) -> Result<Option<ExitStatus>> {
    let Some(path) = resolve_managed_binary(ext_name, root)? else {
        return Ok(None);
    };
    let mut command = build_managed_command(&path, subcommand, args)?;
    let status = command.status().with_context(|| format!("failed to run {}", path.display()))?;
    Ok(Some(status))
}

fn run_managed_subcommand_output_with_root(
    ext_name: &str,
    subcommand: &str,
    args: &[OsString],
    root: &Path,
) -> Result<Option<Output>> {
    let Some(path) = resolve_managed_binary(ext_name, root)? else {
        return Ok(None);
    };
    let mut command = build_managed_command(&path, subcommand, args)?;
    command.stdin(Stdio::null());
    let output = command.output().with_context(|| format!("failed to run {}", path.display()))?;
    Ok(Some(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extension::installed_path;
    #[cfg(unix)]
    use crate::extension::{
        InstalledExtension, InstalledState, managed_binary_path, run_remove_with_root,
        save_installed_state,
    };
    #[cfg(unix)]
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
    fn missing_extension_and_unregistered_bin_return_none_and_corrupt_state_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(run_managed_subcommand_with_root("delete", "delete", &[], root).unwrap().is_none());

        #[cfg(unix)]
        {
            write_executable(&managed_binary_path(root, "delete"), "#!/bin/sh\nexit 0\n");
            assert!(
                run_managed_subcommand_with_root("delete", "delete", &[], root).unwrap().is_none()
            );
        }

        fs::create_dir_all(root).unwrap();
        fs::write(installed_path(root), "{not valid json").unwrap();
        assert!(run_managed_subcommand_with_root("delete", "delete", &[], root).is_err());
    }

    #[cfg(unix)]
    fn run_installed_probe(root: &Path) {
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

    #[cfg(unix)]
    #[test]
    fn managed_subcommand_overrides_inherited_recall_bin_without_unsafe() {
        let test_bin = std::env::current_exe().unwrap();
        if std::env::var_os("RECALL_MANAGED_BRIDGE_CHILD").is_some() {
            assert_eq!(std::env::var_os("RECALL_BIN"), Some(OsString::from("/nonexistent/recall")));
            let dir = tempfile::tempdir().unwrap();
            run_installed_probe(dir.path());
            return;
        }
        let status = Command::new(&test_bin)
            .env("RECALL_MANAGED_BRIDGE_CHILD", "1")
            .env("RECALL_BIN", "/nonexistent/recall")
            .args([
                "--exact",
                "extension::managed::tests::managed_subcommand_overrides_inherited_recall_bin_without_unsafe",
                "--nocapture",
            ])
            .status()
            .unwrap();
        assert!(status.success());
    }
}
