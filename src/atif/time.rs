use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TimestampError {
    OutOfRange(i64),
    InvalidTimestamp(String),
}

impl fmt::Display for TimestampError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange(ms) => write!(f, "unix millisecond timestamp out of range: {ms}"),
            Self::InvalidTimestamp(raw) => write!(f, "invalid RFC 3339 timestamp: {raw}"),
        }
    }
}

impl std::error::Error for TimestampError {}

pub(crate) fn format_rfc3339_utc(unix_ms: i64) -> Result<String, TimestampError> {
    let ts = jiff::Timestamp::from_millisecond(unix_ms)
        .map_err(|_| TimestampError::OutOfRange(unix_ms))?;
    Ok(ts.to_string())
}

pub(crate) fn parse_rfc3339_ms(text: &str) -> Result<i64, TimestampError> {
    let invalid = || TimestampError::InvalidTimestamp(text.to_owned());
    let (datetime, tail) = text.split_at_checked(19).ok_or_else(invalid)?;
    let bytes = datetime.as_bytes();
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't'))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return Err(invalid());
    }
    let offset = if let Some(digits) = tail.strip_prefix('.') {
        let end = digits.bytes().take_while(u8::is_ascii_digit).count();
        if end == 0 {
            return Err(invalid());
        }
        &digits[end..]
    } else {
        tail
    };
    match offset.as_bytes() {
        [b'Z' | b'z'] => {}
        [b'+' | b'-', h1, h2, b':', m1, m2]
            if h1.is_ascii_digit()
                && h2.is_ascii_digit()
                && m1.is_ascii_digit()
                && m2.is_ascii_digit()
                && offset.get(1..3).is_some_and(|hh| hh <= "23")
                && offset.get(4..6).is_some_and(|mm| mm <= "59") => {}
        _ => return Err(invalid()),
    }

    let normalized = limit_fraction(text);
    let parsed: jiff::Timestamp = normalized.parse().map_err(|_| invalid())?;
    let millis =
        i64::try_from(parsed.as_nanosecond().div_euclid(1_000_000)).map_err(|_| invalid())?;
    Ok(if text.get(17..19) == Some("60") { millis + 1000 } else { millis })
}

fn limit_fraction(text: &str) -> std::borrow::Cow<'_, str> {
    if let Some(digits) = text.get(20..).filter(|_| text.as_bytes().get(19) == Some(&b'.')) {
        let end = digits.bytes().take_while(u8::is_ascii_digit).count();
        if end > 9 {
            return format!("{}{}", &text[..29], &digits[end..]).into();
        }
    }
    text.into()
}
