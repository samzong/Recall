use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

mod archive;
mod catalog;
mod managed;
pub(crate) mod transport;

#[cfg(test)]
pub(crate) use archive::install_from_archive_with_root;
pub(crate) use archive::run_install_from_archive;
use archive::{find_unpacked_binary, unpack_archive, verify_sha256};
use catalog::{fetch_catalog, select_latest, select_latest_from_extension};
pub(crate) use managed::run_managed_subcommand;

pub(crate) fn remote_binary(provider: &str) -> Result<PathBuf> {
    remote_binary_with_root(provider, &extension_root()?)
}

fn remote_binary_with_root(provider: &str, root: &Path) -> Result<PathBuf> {
    validate_extension_name(provider)?;
    let installed = load_installed_state(root)?;
    let recorded = installed.extensions.get(provider).with_context(|| {
        format!("remote provider '{provider}' is not installed from the official Recall extension catalog. Run recall ext install {provider}")
    })?;
    let path = installed_binary_path(root, provider, &recorded.version);
    if !is_executable_file(&path) {
        bail!("remote provider is not installed; run recall ext install {provider}");
    }
    let manifest = read_manifest(&path)?;
    if manifest.name != provider {
        bail!("provider manifest name '{}' does not match '{provider}'", manifest.name);
    }
    if manifest.version != recorded.version {
        bail!(
            "remote provider '{provider}' manifest version '{}' does not match installed version '{}'. Run recall ext remove {provider}, then recall ext install {provider}",
            manifest.version,
            recorded.version
        );
    }
    validate_compatibility(&manifest)?;
    if manifest.transport_version.is_none() {
        bail!(
            "extension '{provider}' does not declare a remote transport. Run recall ext upgrade {provider}, then retry"
        );
    }
    Ok(path)
}

const EMPTY_INSTALLED_HELP: &str = "\nExtensions:\n  none\n";

pub(crate) fn installed_extension_binary(name: &str) -> Option<PathBuf> {
    installed_extension_binary_with_root(name, &extension_root().ok()?)
}

pub(crate) fn installed_extension_binary_with_root(name: &str, root: &Path) -> Option<PathBuf> {
    validate_extension_name(name).ok()?;
    if !installed_path(root).exists() {
        return None;
    }
    let state = load_installed_state(root).ok()?;
    let recorded = state.extensions.get(name)?;
    let path = installed_binary_path(root, name, &recorded.version);
    is_executable_file(&path).then_some(path)
}

#[derive(Debug, Deserialize, Serialize)]
struct ExtensionManifest {
    name: String,
    version: String,
    protocol: u32,
    min_recall: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transport_version: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct Catalog {
    schema: u32,
    extensions: BTreeMap<String, CatalogExtension>,
}

#[derive(Debug, Deserialize)]
struct CatalogExtension {
    #[serde(default)]
    description: String,
    versions: BTreeMap<String, CatalogVersion>,
}

#[derive(Debug, Deserialize)]
struct CatalogVersion {
    protocol: u32,
    min_recall: String,
    #[serde(default)]
    transport_version: Option<u32>,
    targets: BTreeMap<String, CatalogTarget>,
}

#[derive(Clone, Debug, Deserialize)]
struct CatalogTarget {
    url: String,
    sha256: String,
}

#[derive(Debug)]
struct SelectedExtension {
    version: String,
    description: String,
    protocol: u32,
    min_recall: String,
    transport_version: Option<u32>,
    target: CatalogTarget,
}

#[derive(Debug, Deserialize, Serialize)]
struct InstalledState {
    schema: u32,
    extensions: BTreeMap<String, InstalledExtension>,
}

#[derive(Debug, Deserialize, Serialize)]
struct InstalledExtension {
    version: String,
    #[serde(default)]
    description: String,
}

pub(crate) fn run_list(available: bool) -> Result<()> {
    let root = extension_root()?;
    if available { list_available(&root) } else { list_installed(&root) }
}

pub(crate) fn run_install(name: &str) -> Result<()> {
    validate_extension_name(name)?;
    let root = extension_root()?;
    let catalog = fetch_catalog()?;
    let selected = select_latest(name, &catalog)?;
    install_selected(&root, name, &selected)
}

pub(crate) fn run_remove(name: &str) -> Result<()> {
    validate_extension_name(name)?;
    let root = extension_root()?;
    run_remove_with_root(name, &root)
}

fn run_remove_with_root(name: &str, root: &Path) -> Result<()> {
    let mut state = load_installed_state(root)?;
    if state.extensions.remove(name).is_none() {
        bail!("extension is not installed: {name}");
    }

    save_installed_state(root, &state)?;
    remove_if_exists(&managed_binary_path(root, name))?;
    remove_dir_if_exists(&root.join("packages").join(name))?;
    println!("Removed {name}");
    Ok(())
}

pub(crate) fn run_upgrade(name: Option<String>) -> Result<()> {
    let root = extension_root()?;
    let state = load_installed_state(&root)?;
    if state.extensions.is_empty() {
        println!("No installed extensions.");
        return Ok(());
    }

    let names = if let Some(name) = name {
        validate_extension_name(&name)?;
        if !state.extensions.contains_key(&name) {
            bail!("extension is not installed: {name}");
        }
        vec![name]
    } else {
        state.extensions.keys().cloned().collect()
    };

    let catalog = fetch_catalog()?;
    for name in names {
        let current = state.extensions.get(&name).expect("checked installed state");
        let selected = select_latest(&name, &catalog)?;
        if semver_key(&selected.version)? <= semver_key(&current.version)? {
            println!("{name} {} is already up to date", current.version);
            continue;
        }
        install_selected(&root, &name, &selected)?;
    }
    Ok(())
}

pub(crate) fn run_external(args: Vec<OsString>) -> Result<ExitStatus> {
    let root = extension_root()?;
    run_external_with_root(args, &root)
}

pub(crate) fn installed_help() -> String {
    let Ok(root) = extension_root() else {
        return EMPTY_INSTALLED_HELP.to_string();
    };
    let Ok(state) = load_installed_state(&root) else {
        return EMPTY_INSTALLED_HELP.to_string();
    };
    format_installed_help(state)
}

fn format_installed_help(state: InstalledState) -> String {
    if state.extensions.is_empty() {
        return EMPTY_INSTALLED_HELP.to_string();
    }
    let mut out = String::from("\nExtensions:\n");
    for (name, extension) in state.extensions {
        if extension.description.is_empty() {
            out.push_str(&format!("  {name}\n"));
        } else {
            out.push_str(&format!("  {name:<12} {}\n", extension.description));
        }
    }
    out
}

fn list_installed(root: &Path) -> Result<()> {
    let state = load_installed_state(root)?;
    if state.extensions.is_empty() {
        println!("No installed extensions.");
        return Ok(());
    }

    println!("Name              Installed   Description");
    for (name, extension) in state.extensions {
        println!("{name:<17} {:<11} {}", extension.version, extension.description);
    }
    Ok(())
}

fn list_available(root: &Path) -> Result<()> {
    let catalog = fetch_catalog()?;
    let installed = load_installed_state(root)?;
    if catalog.extensions.is_empty() {
        println!("No official extensions available.");
        return Ok(());
    }

    println!("Name              Latest      Installed   Description");
    for (name, extension) in catalog.extensions {
        let latest = select_latest_from_extension(&name, &extension)
            .map(|selected| selected.version)
            .unwrap_or_else(|_| "unsupported".to_string());
        let installed_version = installed
            .extensions
            .get(&name)
            .map(|extension| extension.version.as_str())
            .unwrap_or("-");
        println!("{name:<17} {latest:<11} {installed_version:<11} {}", extension.description);
    }
    Ok(())
}

fn run_external_with_root(args: Vec<OsString>, root: &Path) -> Result<ExitStatus> {
    let mut args = args.into_iter();
    let name = args.next().ok_or_else(|| anyhow!("missing extension name"))?;
    let Some(name) = name.to_str() else {
        bail!("extension name must be valid UTF-8");
    };
    validate_extension_name(name)?;
    let path = if installed_path(root).exists() {
        let state = load_installed_state(root)?;
        let recorded = state.extensions.get(name).with_context(|| {
            format!("unknown recall command '{name}' and official extension is not installed")
        })?;
        installed_binary_path(root, name, &recorded.version)
    } else {
        managed_binary_path(root, name)
    };
    if !is_executable_file(&path) {
        bail!("unknown recall command '{name}' and official extension is not installed");
    }
    let mut command = Command::new(&path);
    command.args(args);
    if std::env::var_os("RECALL_BIN").is_none() {
        command.env("RECALL_BIN", std::env::current_exe()?);
    }
    command.status().with_context(|| format!("failed to run {}", path.display()))
}

fn install_selected(root: &Path, name: &str, selected: &SelectedExtension) -> Result<()> {
    let state = load_installed_state(root)?;
    let package_binary = package_binary_path(root, name, &selected.version);
    let bin_path = managed_binary_path(root, name);
    if state.extensions.get(name).map(|extension| extension.version.as_str())
        == Some(selected.version.as_str())
        && is_executable_file(&package_binary)
    {
        if !is_executable_file(&bin_path)
            || !read_manifest(&bin_path)
                .is_ok_and(|manifest| manifest.name == name && manifest.version == selected.version)
        {
            fs::create_dir_all(root.join("bin"))?;
            replace_binary(&package_binary, &bin_path)?;
        }
        println!("{name} {} is already installed", selected.version);
        return Ok(());
    }

    fs::create_dir_all(root)?;
    fs::create_dir_all(root.join("bin"))?;
    fs::create_dir_all(root.join("packages").join(name))?;

    println!("Installing {name} {}...", selected.version);
    let bytes = download(&selected.target.url)?;
    verify_sha256(&bytes, &selected.target.sha256)?;

    let temp = tempfile::Builder::new()
        .prefix("install-")
        .tempdir_in(root)
        .context("failed to create extension install temp dir")?;
    unpack_archive(&bytes, &selected.target.url, temp.path())?;

    let binary_name = binary_name(name);
    let unpacked_binary = find_unpacked_binary(temp.path(), &binary_name)?;
    let manifest = read_manifest(&unpacked_binary)?;
    validate_manifest(
        name,
        &selected.version,
        selected.protocol,
        &selected.min_recall,
        selected.transport_version,
        &manifest,
    )?;

    commit_install(
        root,
        name,
        &selected.version,
        &selected.description,
        &unpacked_binary,
        &manifest,
    )?;
    println!("Installed {name} {}", selected.version);
    Ok(())
}

fn commit_install(
    root: &Path,
    name: &str,
    version: &str,
    description: &str,
    unpacked_binary: &Path,
    manifest: &ExtensionManifest,
) -> Result<()> {
    fs::create_dir_all(root.join("bin"))?;
    let package_binary = package_binary_path(root, name, version);
    let package_dir = package_binary.parent().expect("package binary directory");
    fs::create_dir_all(package_dir)?;
    replace_binary(unpacked_binary, &package_binary)?;
    let mut manifest_file = tempfile::NamedTempFile::new_in(package_dir)?;
    manifest_file.write_all(&serde_json::to_vec_pretty(manifest)?)?;
    manifest_file.as_file().sync_all()?;
    manifest_file.persist(package_dir.join("manifest.json"))?;

    let mut state = load_installed_state(root)?;
    state.extensions.insert(
        name.to_string(),
        InstalledExtension { version: version.to_string(), description: description.to_string() },
    );
    save_installed_state(root, &state)?;
    replace_binary(&package_binary, &managed_binary_path(root, name))?;
    Ok(())
}

fn download(url: &str) -> Result<Vec<u8>> {
    let mut response =
        ureq::get(url).call().with_context(|| format!("failed to download {url}"))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .read_to_end(&mut bytes)
        .context("failed to read extension archive")?;
    Ok(bytes)
}

fn validate_manifest(
    name: &str,
    version: &str,
    protocol: u32,
    min_recall: &str,
    transport_version: Option<u32>,
    manifest: &ExtensionManifest,
) -> Result<()> {
    if manifest.name != name {
        bail!("manifest name '{}' does not match extension '{name}'", manifest.name);
    }
    if manifest.version != version {
        bail!("manifest version '{}' does not match catalog version '{version}'", manifest.version);
    }
    if manifest.protocol != protocol {
        bail!(
            "manifest protocol {} does not match catalog protocol {}",
            manifest.protocol,
            protocol
        );
    }
    if manifest.min_recall != min_recall {
        bail!(
            "manifest min_recall '{}' does not match catalog min_recall '{}'",
            manifest.min_recall,
            min_recall
        );
    }
    if let Some(version) = transport_version
        && manifest.transport_version != Some(version)
    {
        bail!("manifest transport_version does not match catalog transport_version {version}");
    }
    validate_compatibility(manifest)
}

fn validate_compatibility(manifest: &ExtensionManifest) -> Result<()> {
    if manifest.protocol == 0 {
        bail!("unsupported CLI protocol {}", manifest.protocol);
    }
    if manifest.protocol > crate::PROTOCOL_VERSION {
        bail!("extension requires CLI protocol {}; upgrade Recall", manifest.protocol);
    }
    if semver_key(&manifest.min_recall)? > semver_key(env!("CARGO_PKG_VERSION"))? {
        bail!("extension requires Recall {} or later; upgrade Recall", manifest.min_recall);
    }
    if let Some(version) = manifest.transport_version
        && version != transport::VERSION
    {
        bail!("unsupported remote transport version {version}");
    }
    Ok(())
}

fn load_installed_state(root: &Path) -> Result<InstalledState> {
    let path = installed_path(root);
    if !path.exists() {
        return Ok(InstalledState { schema: 1, extensions: BTreeMap::new() });
    }
    let content =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let state: InstalledState =
        serde_json::from_str(&content).context("invalid installed extension state")?;
    if state.schema != 1 {
        bail!("unsupported installed extension state schema {}", state.schema);
    }
    Ok(state)
}

fn save_installed_state(root: &Path, state: &InstalledState) -> Result<()> {
    fs::create_dir_all(root)?;
    let path = installed_path(root);
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&serde_json::to_vec_pretty(state)?)
        .with_context(|| format!("failed to write {}", path.display()))?;
    temp.as_file().sync_all()?;
    temp.persist(&path).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

fn read_manifest(path: &Path) -> Result<ExtensionManifest> {
    let output = transport::manifest_output(path)?;
    let manifest: ExtensionManifest =
        serde_json::from_slice(&output).context("invalid extension manifest JSON")?;
    Ok(manifest)
}

fn target_triple() -> Result<String> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("aarch64", "macos") => Ok("aarch64-apple-darwin".to_string()),
        ("x86_64", "macos") => Ok("x86_64-apple-darwin".to_string()),
        ("aarch64", "linux") => Ok("aarch64-unknown-linux-gnu".to_string()),
        ("x86_64", "linux") => Ok("x86_64-unknown-linux-gnu".to_string()),
        ("x86_64", "windows") => Ok("x86_64-pc-windows-msvc".to_string()),
        (arch, os) => bail!("unsupported extension target: {arch}-{os}"),
    }
}

fn semver_key(version: &str) -> Result<semver::Version> {
    let mut version = semver::Version::parse(version)?;
    version.build = semver::BuildMetadata::EMPTY;
    Ok(version)
}

pub(crate) fn validate_extension_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.starts_with('-')
        || !name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
    {
        bail!("invalid extension name: {name}");
    }
    Ok(())
}

#[cfg(not(test))]
fn extension_root() -> Result<PathBuf> {
    Ok(dirs::data_dir()
        .ok_or_else(|| anyhow!("cannot determine data directory"))?
        .join("recall")
        .join("extensions"))
}

#[cfg(test)]
fn extension_root() -> Result<PathBuf> {
    Ok(std::env::temp_dir().join(format!("recall-test-isolated-extensions-{}", std::process::id())))
}

fn installed_path(root: &Path) -> PathBuf {
    root.join("installed.json")
}

fn managed_binary_path(root: &Path, name: &str) -> PathBuf {
    root.join("bin").join(binary_name(name))
}

fn package_binary_path(root: &Path, name: &str, version: &str) -> PathBuf {
    root.join("packages").join(name).join(version).join(binary_name(name))
}

fn installed_binary_path(root: &Path, name: &str, version: &str) -> PathBuf {
    let package_binary = package_binary_path(root, name, version);
    if is_executable_file(&package_binary) {
        package_binary
    } else {
        managed_binary_path(root, name)
    }
}

fn replace_binary(source: &Path, destination: &Path) -> Result<()> {
    let parent = destination.parent().context("extension binary directory is missing")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut fs::File::open(source)?, temp.as_file_mut())?;
    make_executable(temp.path())?;
    temp.as_file().sync_all()?;
    temp.persist(destination)
        .with_context(|| format!("failed to install {}", destination.display()))?;
    Ok(())
}

fn binary_name(name: &str) -> String {
    let extension = std::env::consts::EXE_EXTENSION;
    if extension.is_empty() {
        format!("recall-{name}")
    } else {
        format!("recall-{name}.{extension}")
    }
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("failed to remove {}", path.display())),
    }
}

fn remove_dir_if_exists(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("failed to remove {}", path.display())),
    }
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let Ok(metadata) = path.metadata() else {
        return false;
    };
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .with_context(|| format!("failed to mark {} executable", path.display()))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests;
