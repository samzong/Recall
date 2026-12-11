use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::Value;
use tracing::debug;

pub(super) fn load_chat_document(path: &Path) -> Option<Value> {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("jsonl") => replay_chat_jsonl(path),
        Some("json") => match fs::read_to_string(path) {
            Ok(content) => match serde_json::from_str(&content) {
                Ok(value) => Some(value),
                Err(error) => {
                    debug!("failed to parse copilot chat session {}: {error}", path.display());
                    None
                }
            },
            Err(error) => {
                debug!("failed to read copilot chat session {}: {error}", path.display());
                None
            }
        },
        _ => None,
    }
}

fn replay_chat_jsonl(path: &Path) -> Option<Value> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) => {
            debug!("failed to read copilot chat session {}: {error}", path.display());
            return None;
        }
    };
    let mut doc = None;
    let mut malformed_line = None;
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line_number = index + 1;
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                debug!(
                    "failed to read copilot chat jsonl line {line_number} in {}: {error}",
                    path.display()
                );
                return None;
            }
        };
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        if let Some(malformed_line) = malformed_line {
            debug!(
                "malformed copilot chat jsonl line {malformed_line} before line {line_number} in {}",
                path.display()
            );
            return None;
        }
        let event: Value = match serde_json::from_str(line) {
            Ok(event) => event,
            Err(error) => {
                debug!(
                    "failed to parse copilot chat jsonl line {line_number} in {}: {error}",
                    path.display()
                );
                doc.as_ref()?;
                malformed_line = Some(line_number);
                continue;
            }
        };
        if apply_event(&mut doc, &event).is_none() {
            debug!(
                "invalid copilot chat jsonl mutation at line {line_number} in {}",
                path.display()
            );
            return None;
        }
    }
    doc
}

fn apply_event(doc: &mut Option<Value>, event: &Value) -> Option<()> {
    match event.get("kind")?.as_u64()? {
        0 => {
            *doc = Some(event.get("v")?.clone());
            Some(())
        }
        1 => apply_set(doc.as_mut()?, event.get("k"), event.get("v").cloned()),
        2 => {
            let values = match event.get("v") {
                None => None,
                Some(value) => Some(value.as_array()?),
            };
            let truncate_to = match event.get("i").filter(|value| !value.is_null()) {
                None => None,
                Some(value) => Some(usize::try_from(value.as_u64()?).ok()?),
            };
            apply_push(doc.as_mut()?, event.get("k"), values, truncate_to)
        }
        3 => apply_delete(doc.as_mut()?, event.get("k")),
        _ => None,
    }
}

enum PathSeg {
    Key(String),
    Index(usize),
}

fn path_segs(path: Option<&Value>) -> Option<Vec<PathSeg>> {
    let segments = path?.as_array()?;
    let mut out = Vec::with_capacity(segments.len());
    for segment in segments {
        if let Some(key) = segment.as_str() {
            out.push(PathSeg::Key(key.to_string()));
        } else {
            out.push(PathSeg::Index(usize::try_from(segment.as_u64()?).ok()?));
        }
    }
    Some(out)
}

fn apply_set(root: &mut Value, path: Option<&Value>, value: Option<Value>) -> Option<()> {
    let segs = path_segs(path)?;
    if segs.is_empty() {
        if let Some(value) = value {
            *root = value;
        }
        return Some(());
    }
    let mut current = root;
    for seg in segs.iter().take(segs.len() - 1) {
        current = descend_existing(current, seg)?;
    }
    assign_last(current, segs.last()?, value)
}

fn apply_push(
    root: &mut Value,
    path: Option<&Value>,
    values: Option<&Vec<Value>>,
    truncate_to: Option<usize>,
) -> Option<()> {
    let segs = path_segs(path)?;
    let (last, parents) = segs.split_last()?;
    let mut current = root;
    for seg in parents {
        current = descend_existing(current, seg)?;
    }
    let slot = match last {
        PathSeg::Key(key) => {
            current.as_object_mut()?.entry(key.clone()).or_insert_with(|| Value::Array(Vec::new()))
        }
        PathSeg::Index(index) => {
            let array = current.as_array_mut()?;
            if *index == array.len() {
                array.push(Value::Array(Vec::new()));
            }
            array.get_mut(*index)?
        }
    };
    if slot.is_null() {
        *slot = Value::Array(Vec::new());
    }
    let array = slot.as_array_mut()?;
    if let Some(len) = truncate_to {
        if len > array.len() {
            return None;
        }
        array.truncate(len);
    }
    if let Some(values) = values {
        array.extend(values.iter().cloned());
    }
    Some(())
}

fn apply_delete(root: &mut Value, path: Option<&Value>) -> Option<()> {
    let segs = path_segs(path)?;
    let (last, parents) = segs.split_last()?;
    let mut current = root;
    for seg in parents {
        current = descend_existing(current, seg)?;
    }
    match last {
        PathSeg::Key(key) => {
            current.as_object_mut()?.remove(key);
        }
        PathSeg::Index(index) => {
            let array = current.as_array_mut()?;
            if *index >= array.len() {
                return None;
            }
            array.remove(*index);
        }
    }
    Some(())
}

fn descend_existing<'a>(parent: &'a mut Value, seg: &PathSeg) -> Option<&'a mut Value> {
    match seg {
        PathSeg::Key(key) => parent.as_object_mut()?.get_mut(key),
        PathSeg::Index(index) => parent.as_array_mut()?.get_mut(*index),
    }
}

fn assign_last(parent: &mut Value, seg: &PathSeg, value: Option<Value>) -> Option<()> {
    match seg {
        PathSeg::Key(key) => {
            let object = parent.as_object_mut()?;
            if let Some(value) = value {
                object.insert(key.clone(), value);
            } else {
                object.remove(key);
            }
        }
        PathSeg::Index(index) => {
            let value = value.unwrap_or(Value::Null);
            let array = parent.as_array_mut()?;
            if *index == array.len() {
                array.push(value);
            } else {
                *array.get_mut(*index)? = value;
            }
        }
    }
    Some(())
}
