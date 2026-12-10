//! Timestamp formatting that matches the legacy Go catalogue byte for byte.
//!
//! `books.modified_at` is part of the sync cache key. If these strings differ from
//! what Go's `time.RFC3339Nano` produced, every file looks changed: it is re-hashed
//! and its metadata is rewritten. Keep this exact.

use std::time::SystemTime;
use time::OffsetDateTime;

fn utc(time: SystemTime) -> OffsetDateTime {
    OffsetDateTime::from(time).to_offset(time::UtcOffset::UTC)
}

fn date_time(value: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute(),
        value.second()
    )
}

/// Go `time.RFC3339Nano` in UTC: fractional seconds with trailing zeros removed,
/// and no fraction at all when it is zero.
pub fn rfc3339_nano(time: SystemTime) -> String {
    let value = utc(time);
    let mut text = date_time(value);
    let nanos = value.nanosecond();
    if nanos != 0 {
        let fraction = format!("{nanos:09}");
        text.push('.');
        text.push_str(fraction.trim_end_matches('0'));
    }
    text.push('Z');
    text
}

/// Go `time.RFC3339` in UTC (whole seconds).
pub fn rfc3339(time: SystemTime) -> String {
    format!("{}Z", date_time(utc(time)))
}

pub fn now_nano() -> String {
    rfc3339_nano(SystemTime::now())
}

pub fn now() -> String {
    rfc3339(SystemTime::now())
}

/// Trash and organization run id, Go layout `20060102T150405.000000000Z`.
/// Sorts chronologically as text.
pub fn run_id() -> String {
    let value = utc(SystemTime::now());
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}.{:09}Z",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute(),
        value.second(),
        value.nanosecond()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn matches_go_rfc3339_nano() {
        // Expected values produced by Go's time.RFC3339Nano.
        let at = |nanos| UNIX_EPOCH + Duration::new(1_700_000_000, nanos);
        assert_eq!(rfc3339_nano(at(0)), "2023-11-14T22:13:20Z");
        assert_eq!(rfc3339_nano(at(500_000_000)), "2023-11-14T22:13:20.5Z");
        assert_eq!(
            rfc3339_nano(at(123_456_789)),
            "2023-11-14T22:13:20.123456789Z"
        );
        assert_eq!(rfc3339_nano(at(120_000_000)), "2023-11-14T22:13:20.12Z");
        assert_eq!(rfc3339(at(120_000_000)), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn run_ids_are_fixed_width() {
        let id = run_id();
        assert_eq!(id.len(), "20060102T150405.000000000Z".len());
        assert!(id.ends_with('Z'));
    }
}
