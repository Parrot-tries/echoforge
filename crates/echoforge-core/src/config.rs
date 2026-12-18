//! Typed configuration with documented defaults and validation (WP-036).
//!
//! The configuration file is `config.toml` inside the ECHOFORGE data
//! directory. Unknown keys are rejected so a typo cannot silently disable a
//! safety limit. Every value is validated before any observer starts.
//!
//! The observer-related settings (`max_pending_events`,
//! `reconcile_interval_secs`, `builtin_excludes_enabled`) are defined and
//! validated now; the observation engine that consumes them arrives in M2.

use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

/// Version of the configuration file format.
pub const CONFIG_VERSION: u32 = 1;

/// Version of the logical data model stored in SQLite.
pub const DATA_MODEL_VERSION: u32 = 1;

/// Lower bound for the observer's bounded pending-event queue.
pub const MIN_PENDING_EVENTS: u32 = 16;
/// Upper bound for the observer's bounded pending-event queue.
pub const MAX_PENDING_EVENTS: u32 = 1_000_000;
/// Lower bound for the reconciliation interval.
pub const MIN_RECONCILE_INTERVAL_SECS: u32 = 10;
/// Upper bound for the reconciliation interval.
pub const MAX_RECONCILE_INTERVAL_SECS: u32 = 86_400;

/// Simple log levels accepted in the configuration file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    #[default]
    Warn,
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Effective typed configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub config_version: u32,
    pub log_level: LogLevel,
    pub max_pending_events: u32,
    pub reconcile_interval_secs: u32,
    pub builtin_excludes_enabled: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            log_level: LogLevel::Warn,
            max_pending_events: 4096,
            reconcile_interval_secs: 300,
            builtin_excludes_enabled: true,
        }
    }
}

impl Config {
    /// Parse and validate configuration TOML. Returns the config and the set
    /// of keys that were explicitly present in the file, which the CLI uses
    /// to report each effective setting's source.
    pub fn from_toml_str(raw: &str) -> Result<(Self, BTreeSet<String>), CoreError> {
        let table: toml::Table =
            raw.parse::<toml::Table>()
                .map_err(|err| CoreError::ConfigParse {
                    message: err.to_string(),
                })?;
        let explicit: BTreeSet<String> = table.keys().cloned().collect();
        let config: Config =
            toml::Value::Table(table)
                .try_into()
                .map_err(|err: toml::de::Error| CoreError::ConfigParse {
                    message: err.to_string(),
                })?;
        config.validate()?;
        Ok((config, explicit))
    }

    /// Validate every value against its documented bounds.
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.config_version != CONFIG_VERSION {
            return Err(CoreError::InvalidConfig {
                field: "config_version",
                reason: format!(
                    "unsupported version {}; this build supports version {CONFIG_VERSION}",
                    self.config_version
                ),
            });
        }
        if !(MIN_PENDING_EVENTS..=MAX_PENDING_EVENTS).contains(&self.max_pending_events) {
            return Err(CoreError::InvalidConfig {
                field: "max_pending_events",
                reason: format!(
                    "must be between {MIN_PENDING_EVENTS} and {MAX_PENDING_EVENTS}, got {}",
                    self.max_pending_events
                ),
            });
        }
        if !(MIN_RECONCILE_INTERVAL_SECS..=MAX_RECONCILE_INTERVAL_SECS)
            .contains(&self.reconcile_interval_secs)
        {
            return Err(CoreError::InvalidConfig {
                field: "reconcile_interval_secs",
                reason: format!(
                    "must be between {MIN_RECONCILE_INTERVAL_SECS} and {MAX_RECONCILE_INTERVAL_SECS}, got {}",
                    self.reconcile_interval_secs
                ),
            });
        }
        Ok(())
    }

    /// Render a commented default configuration file.
    pub fn to_toml_string(&self) -> String {
        format!(
            "# ECHOFORGE configuration. Local only: ECHOFORGE makes no network requests.\n\
             # Unknown keys are rejected. Run `echoforge config show` to see effective values and sources.\n\
             config_version = {}\n\
             log_level = \"{}\"\n\
             max_pending_events = {}          # observer queue bound ({}..={})\n\
             reconcile_interval_secs = {}      # periodic reconciliation interval ({}..={})\n\
             builtin_excludes_enabled = {}     # built-in generated-directory exclusions\n",
            self.config_version,
            self.log_level.as_str(),
            self.max_pending_events,
            MIN_PENDING_EVENTS,
            MAX_PENDING_EVENTS,
            self.reconcile_interval_secs,
            MIN_RECONCILE_INTERVAL_SECS,
            MAX_RECONCILE_INTERVAL_SECS,
            self.builtin_excludes_enabled,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let config = Config::default();
        config.validate().unwrap();
        assert_eq!(config.config_version, CONFIG_VERSION);
        assert!(!config.log_level.to_string().is_empty());
    }

    #[test]
    fn empty_file_uses_defaults() {
        let (config, explicit) = Config::from_toml_str("").unwrap();
        assert_eq!(config, Config::default());
        assert!(explicit.is_empty());
    }

    #[test]
    fn partial_file_tracks_explicit_keys_and_keeps_defaults() {
        let (config, explicit) =
            Config::from_toml_str("log_level = \"info\"\nmax_pending_events = 128\n").unwrap();
        assert_eq!(config.log_level, LogLevel::Info);
        assert_eq!(config.max_pending_events, 128);
        assert_eq!(config.reconcile_interval_secs, 300);
        assert_eq!(
            explicit,
            BTreeSet::from(["log_level".to_string(), "max_pending_events".to_string()])
        );
    }

    #[test]
    fn rendered_toml_round_trips() {
        let config = Config::default();
        let rendered = config.to_toml_string();
        let (parsed, explicit) = Config::from_toml_str(&rendered).unwrap();
        assert_eq!(parsed, config);
        assert_eq!(explicit.len(), 5);
    }

    #[test]
    fn rejects_unknown_keys_and_bad_types() {
        let err = Config::from_toml_str("mystery = true\n").unwrap_err();
        assert!(matches!(err, CoreError::ConfigParse { .. }), "{err}");
        assert!(err.to_string().contains("mystery"), "{err}");

        let err = Config::from_toml_str("log_level = \"loud\"\n").unwrap_err();
        assert!(matches!(err, CoreError::ConfigParse { .. }), "{err}");

        let err = Config::from_toml_str("max_pending_events = \"many\"\n").unwrap_err();
        assert!(matches!(err, CoreError::ConfigParse { .. }), "{err}");
    }

    #[test]
    fn rejects_out_of_range_values() {
        for bad in [
            "config_version = 2\n",
            "max_pending_events = 0\n",
            "max_pending_events = 1000001\n",
            "reconcile_interval_secs = 1\n",
            "reconcile_interval_secs = 100000\n",
        ] {
            let err = Config::from_toml_str(bad).unwrap_err();
            assert!(
                matches!(err, CoreError::InvalidConfig { .. }),
                "{bad}: {err}"
            );
        }
    }
}
