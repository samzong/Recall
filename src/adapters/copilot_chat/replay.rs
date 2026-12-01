use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::{Map, Value};
use tracing::debug;

use crate::adapters::json_util::json_i64;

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
    let mut lines = BufReader::new(file).lines().map_while(Result::ok).enumerate().peekable();
    let mut doc = None;
    while let Some((index, line)) = lines.next() {
        let is_last = lines.peek().is_none();
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        let event: Value = match serde_json::from_str(line) {
            Ok(event) => event,
            Err(_) => {
                if !is_last {
                    debug!(
                        "skipping malformed copilot chat jsonl line {} in {}",
                        index + 1,
                        path.display()
                    );
                }
                continue;
            }
        };
        match json_i64(event.get("kind")).unwrap_or(-1) {
            0 => doc = event.get("v").cloned(),
            1 => {
                if let Some(root) = doc.as_mut() {
                    apply_set(root, event.get("k"), event.get("v").cloned().unwrap_or(Value::Null));
                }
            }
            2 => {
                if let Some(root) = doc.as_mut() {
                    let values = event.get("v").and_then(Value::as_array);
                    let truncate_to =
                        json_i64(event.get("i")).and_then(|index| usize::try_from(index).ok());
                    apply_push(root, event.get("k"), values, truncate_to);
                }
            }
            3 => {
                if let Some(root) = doc.as_mut() {
                    apply_delete(root, event.get("k"));
                }
            }
            _ => {}
        }
    }
    doc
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
            let index = json_i64(Some(segment)).filter(|index| *index >= 0)?;
            out.push(PathSeg::Index(index as usize));
        }
    }
    Some(out)
}

fn apply_set(root: &mut Value, path: Option<&Value>, value: Value) {
    let Some(segs) = path_segs(path) else {
        return;
    };
    if segs.is_empty() {
        *root = value;
        return;
    }
    let mut current = root;
    for index in 0..segs.len() - 1 {
        current = match get_or_create(current, &segs[index], Some(&segs[index + 1])) {
            Some(next) => next,
            None => return,
        };
    }
    if let Some(last) = segs.last() {
        assign_last(current, last, value);
    }
}

fn apply_push(
    root: &mut Value,
    path: Option<&Value>,
    values: Option<&Vec<Value>>,
    truncate_to: Option<usize>,
) {
    let Some(segs) = path_segs(path) else {
        return;
    };
    if segs.is_empty() {
        return;
    }
    let mut current = root;
    for index in 0..segs.len() - 1 {
        current = match get_or_create(current, &segs[index], Some(&segs[index + 1])) {
            Some(next) => next,
            None => return,
        };
    }
    let Some(last) = segs.last() else {
        return;
    };
    let slot = match last {
        PathSeg::Key(key) => {
            if !current.is_object() {
                *current = Value::Object(Map::new());
            }
            let object = match current.as_object_mut() {
                Some(object) => object,
                None => return,
            };
            object.entry(key.clone()).or_insert_with(|| Value::Array(Vec::new()))
        }
        PathSeg::Index(index) => {
            if !current.is_array() {
                *current = Value::Array(Vec::new());
            }
            let array = match current.as_array_mut() {
                Some(array) => array,
                None => return,
            };
            while array.len() <= *index {
                array.push(Value::Null);
            }
            &mut array[*index]
        }
    };
    if slot.is_null() {
        *slot = Value::Array(Vec::new());
    }
    let Some(array) = slot.as_array_mut() else {
        return;
    };
    if let Some(len) = truncate_to {
        array.truncate(len);
    }
    if let Some(values) = values {
        array.extend(values.iter().cloned());
    }
}

fn apply_delete(root: &mut Value, path: Option<&Value>) {
    let Some(segs) = path_segs(path) else {
        return;
    };
    if segs.is_empty() {
        return;
    }
    let mut current = root;
    for seg in segs.iter().take(segs.len() - 1) {
        current = match descend_existing(current, seg) {
            Some(next) => next,
            None => return,
        };
    }
    match segs.last() {
        Some(PathSeg::Key(key)) => {
            if let Some(object) = current.as_object_mut() {
                object.remove(key);
            }
        }
        Some(PathSeg::Index(index)) => {
            if let Some(array) = current.as_array_mut()
                && *index < array.len()
            {
                array.remove(*index);
            }
        }
        None => {}
    }
}

fn get_or_create<'a>(
    parent: &'a mut Value,
    seg: &PathSeg,
    next: Option<&PathSeg>,
) -> Option<&'a mut Value> {
    let init = match next {
        Some(PathSeg::Index(_)) => Value::Array(Vec::new()),
        _ => Value::Object(Map::new()),
    };
    match seg {
        PathSeg::Key(key) => {
            if !parent.is_object() {
                *parent = Value::Object(Map::new());
            }
            let object = parent.as_object_mut()?;
            if !object.contains_key(key) {
                object.insert(key.clone(), init);
            }
            object.get_mut(key)
        }
        PathSeg::Index(index) => {
            if !parent.is_array() {
                *parent = Value::Array(Vec::new());
            }
            let array = parent.as_array_mut()?;
            while array.len() <= *index {
                array.push(if array.len() == *index { init.clone() } else { Value::Null });
            }
            if array[*index].is_null() {
                array[*index] = init;
            }
            array.get_mut(*index)
        }
    }
}

fn descend_existing<'a>(parent: &'a mut Value, seg: &PathSeg) -> Option<&'a mut Value> {
    match seg {
        PathSeg::Key(key) => parent.as_object_mut()?.get_mut(key),
        PathSeg::Index(index) => parent.as_array_mut()?.get_mut(*index),
    }
}

fn assign_last(parent: &mut Value, seg: &PathSeg, value: Value) {
    match seg {
        PathSeg::Key(key) => {
            if !parent.is_object() {
                *parent = Value::Object(Map::new());
            }
            if let Some(object) = parent.as_object_mut() {
                object.insert(key.clone(), value);
            }
        }
        PathSeg::Index(index) => {
            if !parent.is_array() {
                *parent = Value::Array(Vec::new());
            }
            if let Some(array) = parent.as_array_mut() {
                while array.len() <= *index {
                    array.push(Value::Null);
                }
                array[*index] = value;
            }
        }
    }
}
