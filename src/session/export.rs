use super::*;
use std::io::Write;

#[expect(clippy::too_many_arguments, reason = "Keep the existing command arguments together")]
pub(super) fn cmd_session_export(
    ids: Vec<String>,
    source_filter: Option<&str>,
    source_id: Option<&str>,
    ids_file: Option<PathBuf>,
    format: SessionExportFormat,
    include: Option<&str>,
    output: Option<PathBuf>,
    reject_secrets: bool,
    redact_secrets: bool,
    strip_host_paths: bool,
) -> Result<()> {
    let store = Store::open()?;
    let sources = adapters::source_labels();
    let sessions = resolve_session_refs(&store, &sources, ids, source_filter, source_id, ids_file)?;
    if sessions.is_empty() {
        anyhow::bail!("no sessions selected; pass --id, --ids-file, or --source with --source-id");
    }
    let transform =
        crate::export::ExportTransform { redact_secrets, strip_host_paths, ..Default::default() };

    match format {
        SessionExportFormat::Jsonl => {
            let options = ExportOptions {
                session_ids: sessions.iter().map(|session| session.id.clone()).collect(),
                sources: None,
                time_range: TimeRange::All,
                scope: ProjectScope::Global,
                thread_role: None,
                limit: None,
                includes: crate::export::parse_export_includes(include)?,
            };
            if let Some(path) = output {
                write_jsonl_file_with_transform(
                    &store,
                    &options,
                    &path,
                    reject_secrets,
                    transform,
                )?;
            } else {
                let stdout = std::io::stdout();
                let handle = stdout.lock();
                crate::export::write_jsonl_with_transform(
                    &store,
                    &options,
                    handle,
                    reject_secrets,
                    false,
                    transform,
                )?;
            }
        }
        SessionExportFormat::Text => {
            let snapshot = store.conn.unchecked_transaction()?;
            if reject_secrets {
                for session in &sessions {
                    crate::share::secrets::refuse(
                        &crate::share::secrets::scan_session(
                            session,
                            &store.get_messages(&session.id)?,
                            &store.list_session_events_for_session(&session.id)?,
                            None,
                        ),
                        None,
                    )?;
                }
            }
            let mut content = String::new();
            for (idx, session) in sessions.iter().enumerate() {
                if idx > 0 {
                    content.push_str("\n\n");
                }
                let messages = store.get_messages(&session.id)?;
                let transcript = render_plain_with_transform(session, messages, transform);
                if reject_secrets {
                    crate::share::secrets::refuse(
                        &crate::share::secrets::scan_output(&session.id, &transcript),
                        None,
                    )?;
                }
                content.push_str(&transcript);
            }
            snapshot.commit()?;
            if let Some(path) = output {
                write_file_atomically(&path, |file| Ok(file.write_all(content.as_bytes())?))?;
            } else {
                print!("{content}");
            }
        }
    }
    Ok(())
}

fn render_plain_with_transform(
    session: &Session,
    mut messages: Vec<crate::types::Message>,
    transform: crate::export::ExportTransform,
) -> String {
    if !transform.shapes_records() {
        return transcript::render_plain(session, &messages);
    }
    let shaper = crate::export::Shaper::new(transform, session.directory.as_deref());
    let mut shaped = session.clone();
    shaped.directory =
        shaper.metadata_directory(shaped.directory.take(), shaped.repo_name.as_deref());
    shaper.text(&mut shaped.title);
    for message in &mut messages {
        shaper.text(&mut message.content);
    }
    transcript::render_plain(&shaped, &messages)
}

fn ensure_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn write_jsonl_file(store: &Store, options: &ExportOptions, path: &Path) -> Result<()> {
    write_jsonl_file_with_transform(
        store,
        options,
        path,
        false,
        crate::export::ExportTransform::default(),
    )
}

fn write_jsonl_file_with_transform(
    store: &Store,
    options: &ExportOptions,
    path: &Path,
    reject_secrets: bool,
    transform: crate::export::ExportTransform,
) -> Result<()> {
    write_file_atomically(path, |file| {
        crate::export::write_jsonl_with_transform(
            store,
            options,
            file,
            reject_secrets,
            false,
            transform,
        )
    })
}

pub(crate) fn write_file_atomically(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    ensure_parent_dir(path)?;
    let target = resolve_output_target(path)?;
    let existing_file = match fs::OpenOptions::new().write(true).open(path) {
        Ok(mut file) => {
            if !file.metadata()?.is_file() {
                return write(&mut file);
            }
            Some(file)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let path = target.as_path();
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    #[cfg(unix)]
    let mut builder = tempfile::Builder::new();
    #[cfg(not(unix))]
    let builder = tempfile::Builder::new();
    #[cfg(unix)]
    let existing_metadata = match fs::metadata(path) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    #[cfg(unix)]
    if let Some(metadata) = &existing_metadata {
        let opened = existing_file
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("output target changed: {}", path.display()))?
            .metadata()?;
        anyhow::ensure!(
            opened.dev() == metadata.dev() && opened.ino() == metadata.ino(),
            "output target changed: {}",
            path.display()
        );
    }
    #[cfg(not(unix))]
    drop(existing_file);
    #[cfg(unix)]
    if existing_metadata.is_none() {
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut temp = builder.tempfile_in(parent)?;
    write(temp.as_file_mut())?;
    #[cfg(unix)]
    if let (Some(metadata), Some(source)) = (existing_metadata, existing_file) {
        std::os::unix::fs::fchown(temp.as_file(), Some(metadata.uid()), Some(metadata.gid()))?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        copy_access_acl(&source, temp.as_file())?;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(metadata.permissions().mode() & 0o777))?;
    }
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[expect(unsafe_code, reason = "Preserve file permissions through native ACL APIs")]
fn copy_access_acl(source: &fs::File, target: &fs::File) -> std::io::Result<()> {
    use std::ffi::{c_char, c_int, c_void};
    use std::os::fd::AsRawFd;

    unsafe extern "C" {
        fn fgetxattr(fd: c_int, name: *const c_char, data: *mut c_void, size: usize) -> isize;
        fn fsetxattr(
            fd: c_int,
            name: *const c_char,
            data: *const c_void,
            size: usize,
            flags: c_int,
        ) -> c_int;
        fn fremovexattr(fd: c_int, name: *const c_char) -> c_int;
    }

    const ENODATA: i32 = 61;
    let name = c"system.posix_acl_access".as_ptr();
    let mut acl = vec![0u8; 65536];
    let length = unsafe { fgetxattr(source.as_raw_fd(), name, acl.as_mut_ptr().cast(), acl.len()) };
    if let Ok(size) = usize::try_from(length) {
        if unsafe { fsetxattr(target.as_raw_fd(), name, acl.as_ptr().cast(), size, 0) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    } else {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::Unsupported {
            return Ok(());
        }
        if error.raw_os_error() != Some(ENODATA) {
            return Err(error);
        }
        if unsafe { fremovexattr(target.as_raw_fd(), name) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(ENODATA) {
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "Preserve file permissions through native ACL APIs")]
fn copy_access_acl(source: &fs::File, target: &fs::File) -> std::io::Result<()> {
    use std::ffi::{c_int, c_void};
    use std::os::fd::AsRawFd;

    unsafe extern "C" {
        fn fcopyfile(from: c_int, to: c_int, state: *mut c_void, flags: u32) -> c_int;
    }

    const COPYFILE_ACL: u32 = 1;
    if unsafe {
        fcopyfile(source.as_raw_fd(), target.as_raw_fd(), std::ptr::null_mut(), COPYFILE_ACL)
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn resolve_output_target(path: &Path) -> Result<PathBuf> {
    let mut target = path.to_path_buf();
    for _ in 0..40 {
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let link = fs::read_link(&target)?;
                target = if link.is_absolute() {
                    link
                } else {
                    target
                        .parent()
                        .filter(|parent| !parent.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."))
                        .join(link)
                };
            }
            Ok(_) => return Ok(target),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(target),
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!("too many symbolic links in output path: {}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_write_error_preserves_target_and_removes_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("export.txt");
        fs::write(&path, "original content").unwrap();

        let result = write_file_atomically(&path, |file| {
            file.write_all(b"partial replacement")?;
            Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into())
        });

        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "original content");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn session_export_transform_redacts_secrets_and_strips_host_paths() {
        let store = Store::open_in_memory().unwrap();
        let secret = format!("{}{}", "ghp_", "A".repeat(36));
        let mut session = crate::types::test_support::session("s1");
        session.title = format!("Token {secret} in /work/acme/api/src/lib.rs");
        session.directory = Some("/work/acme/api".into());
        session.repo_name = Some("api".into());
        session.source_file_path = Some("/work/acme/api/.codex/rollout.jsonl".into());
        let messages = vec![crate::types::test_support::message(
            "s1",
            crate::types::Role::User,
            &format!("Use {secret} for /work/acme/api/README.md"),
            0,
        )];
        store
            .persist_session_with_usage_and_events(&session, &messages, &[], None, &[], None)
            .unwrap();

        let transform = crate::export::ExportTransform {
            redact_secrets: true,
            strip_host_paths: true,
            ..Default::default()
        };

        let directory = tempfile::tempdir().unwrap();
        let jsonl_path = directory.path().join("export.jsonl");
        let options = ExportOptions {
            session_ids: vec!["s1".into()],
            sources: None,
            time_range: TimeRange::All,
            scope: ProjectScope::Global,
            thread_role: None,
            limit: None,
            includes: ExportIncludes::full(),
        };
        write_jsonl_file_with_transform(&store, &options, &jsonl_path, false, transform).unwrap();
        let jsonl = fs::read_to_string(&jsonl_path).unwrap();
        let record: serde_json::Value = serde_json::from_str(jsonl.trim()).unwrap();
        assert!(!jsonl.contains(&secret));
        assert!(!jsonl.contains("/work/acme/api"));
        assert!(jsonl.contains("[REDACTED:github_token]"));
        assert_eq!(record["session"]["directory"], "api");
        assert!(record["session"]["source_file_path"].is_null());

        let plain = render_plain_with_transform(&session, messages.clone(), transform);
        assert!(!plain.contains(&secret));
        assert!(!plain.contains("/work/acme/api"));
        assert!(plain.contains("[REDACTED:github_token]"));
        assert!(plain.contains("Directory: api\n"));
        assert!(plain.contains("./README.md"));

        let raw_plain = render_plain_with_transform(
            &session,
            messages,
            crate::export::ExportTransform::default(),
        );
        assert!(raw_plain.contains(&secret));
        assert!(raw_plain.contains("Directory: /work/acme/api\n"));
    }
}
