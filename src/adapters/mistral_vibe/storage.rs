use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::adapters::json_util::jsonl_indexed;

pub(super) struct Plan {
    root: PathBuf,
    manifest_path: PathBuf,
    manifest: Value,
    projection_path: PathBuf,
    chunks: Vec<(PathBuf, String)>,
    journal_path: PathBuf,
}

pub(super) fn read_json(path: &Path) -> anyhow::Result<Value> {
    serde_json::from_slice(&read_bytes(path)?)
        .with_context(|| format!("invalid JSON in {}", path.display()))
}

fn read_bytes(path: &Path) -> anyhow::Result<Vec<u8>> {
    ensure!(
        !fs::symlink_metadata(path)?.file_type().is_symlink(),
        "linked Vibe file {}",
        path.display()
    );
    fs::read(path).with_context(|| format!("cannot read {}", path.display()))
}

fn component(value: Option<&Value>) -> anyhow::Result<&str> {
    let name = value.and_then(Value::as_str).context("missing generation file name")?;
    ensure!(
        !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\']),
        "invalid generation file name"
    );
    Ok(name)
}

fn digest(value: Option<&Value>) -> anyhow::Result<&str> {
    let digest = value.and_then(Value::as_str).context("missing digest")?;
    ensure!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()), "invalid digest");
    Ok(digest)
}

fn checked_json(path: &Path, expected: &str) -> anyhow::Result<Value> {
    let bytes = read_bytes(path)?;
    decode_checked(&bytes, expected)
        .with_context(|| format!("invalid Vibe document {}", path.display()))
}

fn decode_checked(bytes: &[u8], expected: &str) -> anyhow::Result<Value> {
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    ensure!(format!("{:x}", Sha256::digest(body)) == expected, "digest mismatch");
    Ok(serde_json::from_slice(body)?)
}

impl Plan {
    pub(super) fn load(root: &Path) -> anyhow::Result<Self> {
        let pointer = read_json(&root.join("CURRENT"))?;
        ensure!(
            pointer["store_format"] == "mistral.vibe.unified-session-store/v1",
            "unknown Vibe store format"
        );
        ensure!(
            pointer.get("store_format_minor").and_then(Value::as_u64).unwrap_or(1) <= 11,
            "unsupported Vibe store minor"
        );
        let generation = component(pointer.get("generation"))?;
        ensure!(
            generation.len() == 16 && generation.bytes().all(|b| b.is_ascii_digit()),
            "invalid Vibe generation"
        );
        let generation_dir = root.join("generations").join(generation);
        ensure!(
            !fs::symlink_metadata(&generation_dir)?.file_type().is_symlink(),
            "linked Vibe generation"
        );
        let manifest_path = generation_dir.join("manifest.json");
        let manifest = checked_json(&manifest_path, digest(pointer.get("manifest_sha256"))?)?;
        ensure!(
            manifest["session_id"] == pointer["session_id"]
                && manifest["generation"] == pointer["generation"]
                && manifest["snapshot_sequence"] == pointer["snapshot_sequence"],
            "Vibe pointer and manifest disagree"
        );
        let record = &manifest["projection_state"];
        let projection_path = generation_dir.join(component(record.get("path"))?);
        let mut chunks = Vec::new();
        if let Some(digests) = record.get("chunks").and_then(Value::as_array) {
            for value in digests {
                let hash = digest(Some(value))?.to_string();
                let compressed = root.join("chunks").join(format!("{hash}.json.gz"));
                let path = if compressed.exists() {
                    compressed
                } else {
                    root.join("chunks").join(format!("{hash}.json"))
                };
                chunks.push((path, hash));
            }
        }
        let journal = manifest
            .pointer("/recovery_journal_segment/path")
            .and_then(Value::as_str)
            .context("missing journal path")?;
        let name = journal
            .strip_prefix("journal/")
            .and_then(|s| s.strip_suffix(".jsonl"))
            .context("invalid journal path")?;
        ensure!(
            name.len() == 16 && name.bytes().all(|b| b.is_ascii_digit()),
            "invalid journal segment"
        );
        Ok(Self {
            root: root.to_path_buf(),
            manifest_path,
            projection_path,
            chunks,
            journal_path: root.join(journal),
            manifest,
        })
    }

    pub(super) fn files(&self) -> Vec<PathBuf> {
        let mut files = vec![
            self.root.join("CURRENT"),
            self.manifest_path.clone(),
            self.projection_path.clone(),
            self.journal_path.clone(),
        ];
        files.extend(self.chunks.iter().map(|(path, _)| path.clone()));
        files
    }

    pub(super) fn read_projection(&self) -> anyhow::Result<Value> {
        let mut projection = checked_json(
            &self.projection_path,
            digest(self.manifest.pointer("/projection_state/sha256"))?,
        )?;
        ensure!(
            projection["session_id"] == self.manifest["session_id"]
                && projection["snapshot_sequence"] == self.manifest["snapshot_sequence"],
            "Vibe projection identity mismatch"
        );
        let mut entries = projection
            .pointer_mut("/snapshot/history/entries")
            .and_then(Value::as_array_mut)
            .context("missing projection history")?
            .clone();
        for (path, hash) in &self.chunks {
            let bytes = if path.extension().is_some_and(|ext| ext == "gz") {
                let bytes = read_bytes(path)?;
                let mut decoded = Vec::new();
                flate2::read::GzDecoder::new(bytes.as_slice())
                    .take(1_073_741_825)
                    .read_to_end(&mut decoded)?;
                ensure!(decoded.len() <= 1_073_741_824, "Vibe chunk exceeds inflation limit");
                decoded
            } else {
                read_bytes(path)?
            };
            let chunk = decode_checked(&bytes, hash)?;
            entries.extend(chunk.as_array().context("Vibe chunk is not an array")?.iter().cloned());
        }
        let mut state = projection["snapshot"].take();
        let mut sequence =
            self.manifest["snapshot_sequence"].as_u64().context("missing snapshot sequence")?;
        let reader = BufReader::new(fs::File::open(&self.journal_path)?);
        for line in jsonl_indexed(reader.lines()) {
            let (_, record) = line?;
            let next = record["sequence"].as_u64().context("missing journal sequence")?;
            ensure!(Some(next) == sequence.checked_add(1), "Vibe journal sequence gap");
            sequence = next;
            match record["type"].as_str() {
                Some("projection_advanced") => {
                    state = record["payload"]["snapshot"].clone();
                    entries.clone_from(
                        state
                            .pointer("/history/entries")
                            .and_then(Value::as_array)
                            .context("missing journal history")?,
                    );
                }
                Some("projection_delta" | "session_relocated") => {
                    for op in
                        record["payload"]["delta"].as_array().context("missing projection delta")?
                    {
                        apply_op(&mut state, &mut entries, op)?;
                    }
                }
                _ => {}
            }
        }
        state
            .get_mut("history")
            .and_then(Value::as_object_mut)
            .context("missing projection history object")?
            .insert("entries".into(), Value::Array(entries));
        Ok(state)
    }
}

fn apply_op(state: &mut Value, entries: &mut Vec<Value>, op: &Value) -> anyhow::Result<()> {
    match op["op"].as_str() {
        Some("append_entry") => entries.push(op.get("entry").context("missing entry")?.clone()),
        Some("replace_entry") => {
            let index = entries
                .iter()
                .position(|entry| entry["id"] == op["id"])
                .context("missing replaced entry")?;
            entries[index] = op.get("entry").context("missing replacement")?.clone();
        }
        Some("remove_entry") => entries.retain(|entry| entry["id"] != op["id"]),
        Some("set_envelope") => *state = op.get("state").context("missing envelope")?.clone(),
        Some("set_history_entries") => {
            entries.clone_from(op["entries"].as_array().context("missing history entries")?);
        }
        _ => bail!("unknown Vibe projection operation"),
    }
    Ok(())
}
