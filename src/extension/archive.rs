use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

use super::{
    binary_name, commit_install, extension_root, semver_key, services, validate_compatibility,
    validate_extension_name,
};

const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) fn run_install_from_archive(
    name: &str,
    archive: &Path,
    expected_sha256: Option<&str>,
) -> Result<()> {
    validate_extension_name(name)?;
    let root = extension_root()?;
    let _lock = super::source::lock(&root)?;
    super::source::check_name(&root, name)?;
    install_from_archive_with_root(&root, name, archive, expected_sha256)
}

pub(crate) fn install_from_archive_with_root(
    root: &Path,
    name: &str,
    archive: &Path,
    expected_sha256: Option<&str>,
) -> Result<()> {
    let bytes = fs::read(archive)
        .with_context(|| format!("failed to read extension archive {}", archive.display()))?;
    if let Some(expected) = expected_sha256 {
        let expected = expected.trim().to_ascii_lowercase();
        if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            bail!("--sha256 must be 64 hexadecimal characters");
        }
        verify_sha256(&bytes, &expected)?;
    }
    fs::create_dir_all(root)?;
    let temp = tempfile::Builder::new()
        .prefix("install-")
        .tempdir_in(root)
        .context("failed to create extension install temp dir")?;
    unpack_archive(&bytes, &archive.to_string_lossy(), temp.path())?;
    let unpacked_binary = find_unpacked_binary(temp.path(), &binary_name(name))?;
    #[cfg(unix)]
    super::make_executable(&unpacked_binary)?;
    let manifest = services::install_manifest(root, name, &unpacked_binary)?;
    if manifest.name != name {
        bail!("manifest name '{}' does not match extension '{name}'", manifest.name);
    }
    semver_key(&manifest.version)?;
    validate_compatibility(&manifest)?;
    println!("Installing {name} {} from {}...", manifest.version, archive.display());
    let version = manifest.version.clone();
    commit_install(root, "", &unpacked_binary, manifest, super::Source::Archive)?;
    println!("Installed {name} {version}");
    Ok(())
}

pub(super) fn verify_sha256(bytes: &[u8], expected: &str) -> Result<()> {
    let actual = format!("{:x}", Sha256::digest(bytes));
    if actual != expected {
        bail!("sha256 mismatch: expected {expected}, got {actual}");
    }
    Ok(())
}

fn safe_relative(path: &Path) -> Result<PathBuf> {
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(part) => relative.push(part),
            std::path::Component::CurDir => {}
            _ => bail!("archive entry escapes destination: {}", path.display()),
        }
    }
    Ok(relative)
}

fn write_archive_file(
    reader: &mut impl Read,
    target: &Path,
    total: &mut u64,
    mode: Option<u32>,
) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::File::create(target)?;
    let allowed = MAX_UNPACKED_BYTES.saturating_sub(*total);
    let copied = std::io::copy(&mut reader.take(allowed + 1), &mut file)?;
    *total = total.saturating_add(copied);
    if copied > allowed {
        bail!("extension archive exceeds the {} MiB unpacked size limit", MAX_UNPACKED_BYTES >> 20);
    }
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(target, fs::Permissions::from_mode(mode & 0o777))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

pub(super) fn unpack_archive(bytes: &[u8], url: &str, destination: &Path) -> Result<()> {
    let mut total = 0u64;
    #[expect(
        clippy::case_sensitive_file_extension_comparisons,
        reason = "Archive URLs use exact suffixes for both zip and tar.gz"
    )]
    if url.ends_with(".zip") {
        let mut archive =
            zip::ZipArchive::new(Cursor::new(bytes)).context("invalid zip archive")?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).context("invalid zip archive entry")?;
            let name = entry.name().context("invalid zip entry name")?.into_owned();
            let relative = safe_relative(Path::new(&name))?;
            if entry.is_symlink() {
                bail!("archive entry is a symbolic link: {name}");
            }
            let target = destination.join(&relative);
            if entry.is_dir() {
                fs::create_dir_all(&target)?;
                continue;
            }
            let mode = entry.unix_mode();
            write_archive_file(&mut entry, &target, &mut total, mode)?;
        }
        return Ok(());
    }
    if url.ends_with(".tar.gz") {
        let mut archive = tar::Archive::new(GzDecoder::new(Cursor::new(bytes)));
        for entry in archive.entries().context("invalid tar.gz archive")? {
            let mut entry = entry.context("invalid tar.gz archive entry")?;
            let kind = entry.header().entry_type();
            if kind.is_pax_global_extensions() {
                continue;
            }
            let path = entry.path()?.into_owned();
            let relative = safe_relative(&path)?;
            let target = destination.join(&relative);
            if kind.is_dir() {
                fs::create_dir_all(&target)?;
                continue;
            }
            if !kind.is_file() {
                bail!("archive entry is not a regular file: {}", path.display());
            }
            let mode = entry.header().mode().ok();
            write_archive_file(&mut entry, &target, &mut total, mode)?;
        }
        return Ok(());
    }
    bail!("unsupported extension archive type: {url}");
}

pub(super) fn find_unpacked_binary(root: &Path, binary_name: &str) -> Result<PathBuf> {
    for entry in walkdir::WalkDir::new(root) {
        let entry = entry?;
        if entry.file_type().is_file() && entry.file_name() == binary_name {
            return Ok(entry.into_path());
        }
    }
    bail!("extension archive did not contain {binary_name}");
}
