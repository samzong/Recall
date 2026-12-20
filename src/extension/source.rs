use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    ExtensionManifest, InstalledExtension, InstalledState, installed_binary_path,
    is_executable_file, load_installed_state, managed_binary_path, package_binary_path,
    replace_binary, save_installed_state, semver_key,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Source {
    Catalog,
    Archive,
}

#[derive(Deserialize, Serialize)]
struct Package {
    #[serde(flatten)]
    manifest: ExtensionManifest,
    source: Source,
    binary_sha256: String,
}

pub(super) fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    let context = || format!("failed to read {}", path.display());
    let mut binary = File::open(path).with_context(context)?;
    std::io::copy(&mut binary, &mut hash).with_context(context)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn recorded(root: &Path, name: &str, version: &str) -> Option<Source> {
    let binary = package_binary_path(root, name, version);
    let record = fs::read(binary.with_file_name("manifest.json")).ok()?;
    let package: Package = serde_json::from_slice(&record).ok()?;
    (package.manifest.name == name
        && package.manifest.version == version
        && is_executable_file(&binary)
        && package.binary_sha256 == digest(&binary).ok()?)
    .then_some(package.source)
}

pub(super) fn lock(root: &Path) -> Result<File> {
    fs::create_dir_all(root)?;
    let path = root.join("install.lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("Cannot open {}", path.display()))?;
    file.lock().with_context(|| format!("Cannot lock {}", path.display()))?;
    Ok(file)
}

pub(super) fn check_name(root: &Path, name: &str) -> Result<()> {
    let state = load_installed_state(root)?;
    if let Some(other) =
        state.extensions.keys().find(|other| *other != name && name.eq_ignore_ascii_case(other))
    {
        bail!("The extension name {name} conflicts with {other}.");
    }
    Ok(())
}

pub(super) fn same_version(state: &InstalledState, name: &str, version: &str) -> Result<bool> {
    let Some(current) = state.extensions.get(name) else {
        return Ok(false);
    };
    match semver_key(version)?.cmp(&semver_key(&current.version)?) {
        std::cmp::Ordering::Less => {
            bail!("Cannot downgrade {name} from {} to {version}.", current.version)
        }
        std::cmp::Ordering::Equal if current.version != version => bail!(
            "Cannot replace {name} {} with {version} at the same version precedence.",
            current.version
        ),
        std::cmp::Ordering::Equal => Ok(true),
        std::cmp::Ordering::Greater => Ok(false),
    }
}

pub(super) fn check_content(root: &Path, name: &str, version: &str, sha256: &str) -> Result<()> {
    if digest(&installed_binary_path(root, name, version))? != sha256 {
        bail!("Cannot replace {name} {version} with different content.");
    }
    Ok(())
}

pub(super) fn commit_install(
    root: &Path,
    description: &str,
    unpacked_binary: &Path,
    manifest: ExtensionManifest,
    source: Source,
) -> Result<()> {
    if manifest.name == "services" {
        eprintln!(
            "The services command belongs to Recall. Run this extension with recall -- services."
        );
    }
    let package = Package { manifest, source, binary_sha256: digest(unpacked_binary)? };
    let name = &package.manifest.name;
    let version = &package.manifest.version;
    let mut state = load_installed_state(root)?;
    let package_binary = package_binary_path(root, name, version);
    let package_dir = package_binary.parent().context("missing package binary directory")?;
    let same_version = same_version(&state, name, version)?;
    if same_version {
        check_content(root, name, version, &package.binary_sha256)?;
    }
    fs::create_dir_all(root.join("bin"))?;
    fs::create_dir_all(package_dir)?;
    let mut manifest_file = tempfile::NamedTempFile::new_in(package_dir)?;
    manifest_file.write_all(&serde_json::to_vec_pretty(&package)?)?;
    manifest_file.as_file().sync_all()?;
    let manifest_path = package_dir.join("manifest.json");
    let resume = super::services::before_switch(root, &state, &package.manifest, source)?;
    if !same_version || !is_executable_file(&package_binary) {
        replace_binary(unpacked_binary, &package_binary)?;
    }
    let pending = if same_version {
        Some(manifest_file)
    } else {
        manifest_file.persist(&manifest_path)?;
        None
    };
    state.extensions.insert(
        name.clone(),
        InstalledExtension { version: version.clone(), description: description.to_string() },
    );
    save_installed_state(root, &state)?;
    if let Some(file) = pending {
        file.persist(manifest_path)?;
    }
    replace_binary(&package_binary, &managed_binary_path(root, name))?;
    if resume {
        super::services::start(root, name, version, true)?;
    }
    Ok(())
}
