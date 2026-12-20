use std::io;

use serde_json::Value;

pub(crate) fn rfc3339_ms(value: Option<&Value>) -> Option<i64> {
    let text = value?.as_str()?;
    chrono::DateTime::parse_from_rfc3339(text).ok().map(|dt| dt.timestamp_millis())
}

pub(crate) fn json_i64(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    value.as_i64().or_else(|| timestamp_integer(value.as_f64()?))
}

pub(super) fn timestamp_integer(value: f64) -> Option<i64> {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if !(-LIMIT..LIMIT).contains(&value) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "The range check permits only representable integers after truncation toward zero"
    )]
    Some(value as i64)
}

pub(crate) fn jsonl_indexed(
    lines: impl IntoIterator<Item = io::Result<String>>,
) -> impl Iterator<Item = io::Result<(usize, Value)>> {
    lines.into_iter().enumerate().filter_map(|(index, line)| match line {
        Ok(line) => {
            let trimmed = line.trim().trim_start_matches('\u{feff}');
            if trimmed.is_empty() {
                None
            } else {
                serde_json::from_str::<Value>(trimmed).ok().map(|value| Ok((index, value)))
            }
        }
        Err(error) => Some(Err(error)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonl_indexed_strips_utf8_bom() {
        let lines = [Ok("\u{feff}{\"type\":\"user\"}".to_string())];
        let items: Vec<_> = jsonl_indexed(lines).collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].1.get("type").and_then(Value::as_str), Some("user"));
    }
}

pub(crate) fn usage_json_i64(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(value) = value.as_i64() {
        return Some(value);
    }
    if let Some(value) = value.as_u64() {
        return i64::try_from(value).ok();
    }
    let value = value.as_f64()?;
    if value.fract() != 0.0 {
        return None;
    }
    timestamp_integer(value).filter(|&n| n != i64::MIN)
}

#[cfg(test)]
mod usage_number_tests {
    use super::*;

    #[test]
    fn usage_integers_reject_fractional_and_out_of_range_numbers() {
        for text in ["1.5", "1e100", "9223372036854775808", "-9223372036854775809"] {
            let value: Value = serde_json::from_str(text).unwrap();
            assert_eq!(usage_json_i64(Some(&value)), None, "{text}");
        }
        for value in [i64::MIN, 0, i64::MAX] {
            assert_eq!(usage_json_i64(Some(&serde_json::json!(value))), Some(value));
        }
    }
}

pub(crate) fn block_text(block: &Value) -> Option<&str> {
    if let Some(text) = block.as_str().map(str::trim).filter(|text| !text.is_empty()) {
        return Some(text);
    }
    let kind = block.get("type").and_then(Value::as_str).unwrap_or("text");
    if kind != "text" {
        return None;
    }
    block.get("text").and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

pub(crate) fn usage_json_count(usage: &Value, keys: &[&str]) -> i64 {
    keys.iter().find_map(|key| usage_json_i64(usage.get(*key))).unwrap_or(0).max(0)
}
