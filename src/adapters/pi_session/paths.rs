use super::*;
use std::collections::HashSet;
use walkdir::WalkDir;

pub(in crate::adapters) fn push_existing_unique_dir(
    dirs: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    dir: PathBuf,
) {
    if !dir.is_dir() {
        return;
    }

    let key = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone()).to_string_lossy().to_string();
    if seen.insert(key) {
        dirs.push(dir);
    }
}

pub(in crate::adapters) fn collect_entries(
    session_dirs: &[PathBuf],
    format: Format,
) -> Vec<FileScanEntry> {
    collect_entries_with_issues(session_dirs, format).0
}

pub(in crate::adapters) fn collect_entries_with_issues(
    session_dirs: &[PathBuf],
    format: Format,
) -> (Vec<FileScanEntry>, Vec<crate::adapters::InventoryIssue>) {
    let mut entries = Vec::new();
    let mut issues = Vec::new();
    let mut seen_files = HashSet::new();

    for session_dir in session_dirs {
        match fs::metadata(session_dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                issues.push(crate::adapters::InventoryIssue {
                    path: session_dir.clone(),
                    category: std::io::ErrorKind::Other,
                });
                continue;
            }
            Err(error) => {
                issues.push(crate::adapters::InventoryIssue {
                    path: session_dir.clone(),
                    category: error.kind(),
                });
                continue;
            }
        }

        for entry in WalkDir::new(session_dir) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    issues.push(crate::adapters::InventoryIssue {
                        path: error.path().unwrap_or(session_dir).to_path_buf(),
                        category: error
                            .io_error()
                            .map_or(std::io::ErrorKind::Other, |io| io.kind()),
                    });
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            if !path.is_file() {
                continue;
            }

            let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if !seen_files.insert(key.to_string_lossy().to_string()) {
                continue;
            }

            let stem = match path.file_stem().and_then(|stem| stem.to_str()) {
                Some(stem) if !stem.is_empty() => stem,
                _ => continue,
            };
            let session_id =
                extract_session_id_from_filename(stem).unwrap_or_else(|| stem.to_string());
            let directory = path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                .and_then(|name| decode_session_dir_name(name, format));

            entries.push(FileScanEntry { session_id, stat_target: path.to_path_buf(), directory });
        }
    }

    (entries, issues)
}

pub(in crate::adapters) fn extract_session_id_from_filename(stem: &str) -> Option<String> {
    let candidate = stem.rsplit_once('_').map(|(_, tail)| tail).unwrap_or(stem);
    uuid::Uuid::try_parse(candidate).ok().map(|_| candidate.to_string())
}

pub(in crate::adapters) fn decode_session_dir_name(name: &str, format: Format) -> Option<String> {
    if format == Format::Omp && name == "-" {
        return dirs::home_dir().map(|home| home.to_string_lossy().into_owned());
    }
    let inner = name.strip_prefix("--")?.strip_suffix("--")?;
    if inner.is_empty() {
        return None;
    }
    Some(format!("/{}", inner.replace('-', "/")))
}
