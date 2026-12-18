//! UTC timestamps with explicit local-time display.
//!
//! Stored and serialised values are always UTC, fixed-width RFC 3339 strings
//! with millisecond precision and a trailing `Z`. Human output converts to the
//! machine's local timezone and shows the offset, so a timestamp is never
//! ambiguous when the machine's timezone changes later (WP-016, WP-073).

use crate::error::CoreError;
use chrono::{DateTime, Local, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// An instant stored in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(DateTime<Utc>);

impl Timestamp {
    /// The current instant.
    pub fn now() -> Self {
        Self(Utc::now())
    }

    /// Wrap an existing UTC datetime.
    pub fn from_utc(datetime: DateTime<Utc>) -> Self {
        Self(datetime)
    }

    /// The underlying UTC datetime.
    pub fn as_utc(&self) -> DateTime<Utc> {
        self.0
    }

    /// Canonical storage form: UTC, millisecond precision, trailing `Z`.
    pub fn to_rfc3339(&self) -> String {
        self.0.to_rfc3339_opts(SecondsFormat::Millis, true)
    }

    /// Parse an RFC 3339 timestamp from any offset and convert it to UTC.
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        DateTime::parse_from_rfc3339(raw)
            .map(|parsed| Self(parsed.with_timezone(&Utc)))
            .map_err(|_| CoreError::InvalidTimestamp(raw.to_string()))
    }

    /// Compact UTC form for filenames, for example `20261218T043030Z`.
    pub fn compact_utc(&self) -> String {
        self.0.format("%Y%m%dT%H%M%SZ").to_string()
    }

    /// Human display in local time with the UTC offset, for example
    /// `2026-12-18 10:15:30 +05:45`.
    pub fn display_local(&self) -> String {
        self.0
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S %:z")
            .to_string()
    }

    /// Human display in local time with the UTC instant in parentheses.
    pub fn display_local_with_utc(&self) -> String {
        format!("{} (UTC {})", self.display_local(), self.to_rfc3339())
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_local_with_utc())
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_rfc3339())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Timestamp::parse(&raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_converts_offsets_to_utc() {
        let ts = Timestamp::parse("2026-12-18T10:15:30+05:45").unwrap();
        assert_eq!(ts.to_rfc3339(), "2026-12-18T04:30:30.000Z");
    }

    #[test]
    fn round_trip_keeps_milliseconds() {
        let ts = Timestamp::parse("2026-12-18T04:30:30.123Z").unwrap();
        assert_eq!(ts.to_rfc3339(), "2026-12-18T04:30:30.123Z");
        assert_eq!(Timestamp::parse(&ts.to_rfc3339()).unwrap(), ts);
    }

    #[test]
    fn storage_form_is_utc_with_z() {
        let formatted = Timestamp::now().to_rfc3339();
        assert!(formatted.ends_with('Z'), "{formatted}");
        assert_eq!(formatted.len(), "2026-12-18T04:30:30.123Z".len());
    }

    #[test]
    fn local_display_includes_offset() {
        let ts = Timestamp::parse("2026-12-18T04:30:30Z").unwrap();
        let local = ts.display_local();
        assert!(local.contains("2026-12-18") || local.contains("2026-12-17"));
        let offset = &local[local.len() - 6..];
        assert!(
            offset.starts_with('+') || offset.starts_with('-'),
            "missing offset: {local}"
        );
        assert_eq!(offset.chars().nth(3), Some(':'), "{local}");
    }

    #[test]
    fn rejects_bad_timestamps() {
        for bad in ["", "yesterday", "2026-12-18", "2026-13-40T00:00:00Z"] {
            assert!(Timestamp::parse(bad).is_err(), "{bad}");
        }
    }
}
