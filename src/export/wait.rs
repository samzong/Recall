use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use rusqlite::OptionalExtension;
use serde_json::json;

use crate::db::project_store::{directory_root, join_lexical_segments};
use crate::db::remote_store::digest;
use crate::db::store::Store;
use crate::project_scope::{SelectorForm, classify_selector};

fn keys(selector: &str) -> Result<Vec<String>> {
    let selector = selector.trim();
    if selector.starts_with('/') || Path::new(selector).is_absolute() {
        let path = if selector.starts_with('/') {
            join_lexical_segments(Path::new("/"), selector)
        } else {
            selector.to_owned()
        };
        let root = directory_root(&path);
        return Ok(vec![
            digest(format!("exact:{root}").as_bytes()),
            digest(format!("child:{}", root.to_ascii_lowercase()).as_bytes()),
        ]);
    }
    match classify_selector(selector) {
        SelectorForm::Global => Ok(Vec::new()),
        SelectorForm::Repository(repo) => {
            Ok(vec![digest(format!("remote:{}", repo.remote).as_bytes())])
        }
        _ => bail!("For export wait, set --project to a remote URL, an absolute directory or all."),
    }
}

fn observe(store: &Store, projects: &[Vec<String>]) -> Result<(String, Vec<String>)> {
    let tx = store.conn.unchecked_transaction()?;
    let (generation, high): (String, i64) = tx.query_row(
        "SELECT generation, value FROM export_index, local_counters WHERE name = 'mutation_seq'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut query = tx.prepare("SELECT stamp FROM export_marks WHERE scope = ?1")?;
    let mut marks = Vec::with_capacity(projects.len());
    for keys in projects {
        let mut stamps = Vec::new();
        for key in keys {
            stamps.push(query.query_row([key], |row| row.get::<_, String>(0)).optional()?);
        }
        let global = keys.is_empty().then_some(high);
        let hash = digest(&serde_json::to_vec(&(&generation, keys, stamps, global))?);
        marks.push(hash[..32].to_owned());
    }
    Ok((generation, marks))
}

fn checksum(generation: &str, projects: &[Vec<String>], body: &str) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(1, generation, projects, body))?))
}

#[cfg(unix)]
fn identity(path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

pub(crate) fn run(selectors: Vec<String>, after: Option<&str>, timeout: Duration) -> Result<()> {
    let start = Instant::now();
    let path = Store::default_db_path()?;
    let projects = selectors.iter().map(|s| keys(s)).collect::<Result<Vec<_>>>()?;
    drop(Store::open_at(&path)?);
    #[cfg(unix)]
    let mut file = identity(&path)?;
    #[cfg(unix)]
    let mut reader = Store::open_read_only_at(&path)?;
    loop {
        #[cfg(unix)]
        {
            let current = identity(&path)?;
            if current != file {
                file = current;
                reader = Store::open_read_only_at(&path)?;
            }
        }
        #[cfg(not(unix))]
        let reader = Store::open_read_only_at(&path)?;
        let (generation, marks) = observe(&reader, &projects)?;
        let body = marks.join(".");
        let watermark = format!("{}.{body}", checksum(&generation, &projects, &body)?);
        let mut changed = Vec::new();
        let status = match after {
            None => "initial",
            Some(previous) if previous == watermark => {
                if let Some(remaining) = timeout.checked_sub(start.elapsed()) {
                    std::thread::sleep(remaining.min(Duration::from_millis(250)));
                    continue;
                }
                "timeout"
            }
            Some(previous) => {
                if let Some((signature, prior)) = previous.split_once('.')
                    && signature == checksum(&generation, &projects, prior)?
                {
                    for (i, (old, new)) in prior.split('.').zip(&marks).enumerate() {
                        if old != new {
                            changed.push(i);
                        }
                    }
                    "changed"
                } else {
                    "reset"
                }
            }
        };
        println!(
            "{}",
            json!({"wait_version":1, "watermark":watermark, "status":status, "changed":changed})
        );
        return Ok(());
    }
}
