use std::io;

use serde_json::Value;

pub(crate) trait ValueExt {
    fn val(&self, path: &str) -> Option<&Value>;
    fn str_at(&self, path: &str) -> Option<&str> {
        self.val(path).and_then(Value::as_str)
    }
    fn nonempty_at(&self, path: &str) -> Option<&str> {
        self.str_at(path).filter(|s| !s.is_empty())
    }
    fn nonempty_string_at(&self, path: &str) -> Option<String> {
        self.nonempty_at(path).map(str::to_string)
    }
    fn nonblank_at(&self, path: &str) -> Option<&str> {
        self.str_at(path).filter(|s| !s.trim().is_empty())
    }
    fn nonblank_string_at(&self, path: &str) -> Option<String> {
        self.nonblank_at(path).map(str::to_string)
    }
    fn trimmed_at(&self, path: &str) -> Option<&str> {
        self.str_at(path).map(str::trim).filter(|s| !s.is_empty())
    }
    fn trimmed_string_at(&self, path: &str) -> Option<String> {
        self.trimmed_at(path).map(str::to_string)
    }
    fn bool_at(&self, path: &str) -> Option<bool> {
        self.val(path).and_then(Value::as_bool)
    }
    fn i64_at(&self, path: &str) -> Option<i64> {
        self.val(path).and_then(Value::as_i64)
    }
    fn u64_at(&self, path: &str) -> Option<u64> {
        self.val(path).and_then(Value::as_u64)
    }
    fn ts_at(&self, path: &str) -> Option<i64> {
        json_i64(self.val(path))
    }
    fn rfc3339_at(&self, path: &str) -> Option<i64> {
        rfc3339_ms(self.val(path))
    }
    fn slice_at(&self, path: &str) -> &[Value] {
        self.val(path).and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }
    fn parsed_json_at(&self, path: &str) -> Option<Value> {
        match self.val(path)? {
            Value::String(text) => serde_json::from_str::<Value>(text).ok(),
            other => Some(other.clone()),
        }
    }
}

impl ValueExt for Value {
    fn val(&self, path: &str) -> Option<&Value> {
        if path.starts_with('/') { self.pointer(path) } else { self.get(path) }
    }
}

pub(crate) fn rfc3339_ms(value: Option<&Value>) -> Option<i64> {
    parse_rfc3339_ms(value?.as_str()?)
}

pub(super) fn unix_millis(timestamp: jiff::Timestamp, text: &str) -> Option<i64> {
    let millis = i64::try_from(timestamp.as_nanosecond().div_euclid(1_000_000)).ok()?;
    Some(if text.get(17..19) == Some("60") { millis + 1000 } else { millis })
}

pub(super) fn limit_fraction(text: &str) -> std::borrow::Cow<'_, str> {
    if let Some(digits) = text.get(20..).filter(|_| text.as_bytes().get(19) == Some(&b'.')) {
        let end = digits.bytes().take_while(u8::is_ascii_digit).count();
        if end > 9 {
            return format!("{}{}", &text[..29], &digits[end..]).into();
        }
    }
    text.into()
}

pub(super) fn parse_rfc3339_ms(text: &str) -> Option<i64> {
    let (datetime, tail) = text.split_at_checked(19)?;
    if datetime.as_bytes().get(4) != Some(&b'-') || datetime.as_bytes().get(16) != Some(&b':') {
        return None;
    }
    let offset = if let Some(digits) = tail.strip_prefix('.') {
        let end = digits.bytes().take_while(u8::is_ascii_digit).count();
        if end == 0 {
            return None;
        }
        &digits[end..]
    } else {
        tail
    };
    match offset.as_bytes() {
        [b'Z' | b'z'] => {}
        [b'+' | b'-', _, _, b':', _, _] if offset.get(1..3)? <= "23" => {}
        _ => return None,
    }
    unix_millis(limit_fraction(text).parse().ok()?, text)
}

pub(super) fn naive_utc_ms(text: &str) -> Option<i64> {
    let format = match text.as_bytes().get(10)? {
        b'T' => "%FT%T%.f",
        b' ' => "%F %T%.f",
        _ => return None,
    };
    let dt = jiff::civil::DateTime::strptime(format, limit_fraction(text).as_ref()).ok()?;
    unix_millis(jiff::tz::TimeZone::UTC.to_timestamp(dt).ok()?, text)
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
    fn rfc3339_preserves_historical_precision_and_rejects_invalid_offsets() {
        assert_eq!(parse_rfc3339_ms("2016-12-31T23:59:60.001Z"), Some(1_483_228_800_001));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00.123456789123Z"), Some(123));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00+24:00"), None);
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00Z"), None);
    }

    #[test]
    fn jsonl_indexed_strips_utf8_bom() {
        let lines = [Ok("\u{feff}{\"type\":\"user\"}".to_string())];
        let items: Vec<_> = jsonl_indexed(lines).collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].1.get("type").and_then(Value::as_str), Some("user"));
    }

    #[test]
    fn value_ext_handles_keys_pointers_whitespace_slices_and_json_args() {
        let doc = serde_json::json!({
            "padded": "  hello  ",
            "blank": "   ",
            "empty": "",
            "nested": {"id": "n-1", "flag": true, "n": 42, "items": [1, 2]},
            "args_str": "{\"path\":\"a.rs\"}",
            "args_obj": {"path": "b.rs"}
        });
        assert_eq!(doc.trimmed_at("padded"), Some("hello"));
        assert_eq!(doc.nonblank_at("padded"), Some("  hello  "));
        assert_eq!(doc.nonempty_at("blank"), Some("   "));
        assert_eq!(doc.nonblank_at("blank"), None);
        assert_eq!(doc.nonempty_at("empty"), None);
        assert_eq!(doc.str_at("/nested/id"), Some("n-1"));
        assert_eq!(doc.bool_at("/nested/flag"), Some(true));
        assert_eq!(doc.i64_at("/nested/n"), Some(42));
        assert_eq!(doc.u64_at("/nested/n"), Some(42));
        assert_eq!(doc.slice_at("/nested/items").len(), 2);
        assert!(doc.slice_at("/nested/missing").is_empty());
        assert_eq!(
            doc.parsed_json_at("args_str").and_then(|v| v.trimmed_string_at("path")),
            Some("a.rs".to_string()),
        );
        assert_eq!(
            doc.parsed_json_at("args_obj").and_then(|v| v.trimmed_string_at("path")),
            Some("b.rs".to_string()),
        );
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
