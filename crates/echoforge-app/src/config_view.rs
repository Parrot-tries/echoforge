//! Effective configuration with the source of every setting (WP-036).

use crate::context::App;
use crate::paths::path_text;
use serde::Serialize;
use serde_json::{json, Value};

/// One effective setting, its value and where the value came from.
#[derive(Debug, Clone, Serialize)]
pub struct ConfigEntry {
    pub key: &'static str,
    pub value: Value,
    pub source: String,
}

/// Build the list of effective settings for `echoforge config show`.
///
/// Sources are `flag:--data-dir`, `env:ECHOFORGE_HOME`, `default`, or
/// `config_file` (the value is explicitly present in config.toml).
pub fn effective_config(app: &App) -> Vec<ConfigEntry> {
    let config_source = |key: &str| -> String {
        if app.config_explicit_keys.contains(key) {
            "config_file".to_string()
        } else {
            "default".to_string()
        }
    };

    let cfg = &app.config;
    vec![
        ConfigEntry {
            key: "data_dir",
            value: json!(path_text(&app.data_dir.path)),
            source: app.data_dir.source.label(),
        },
        ConfigEntry {
            key: "config_version",
            value: json!(cfg.config_version),
            source: config_source("config_version"),
        },
        ConfigEntry {
            key: "log_level",
            value: json!(cfg.log_level.as_str()),
            source: config_source("log_level"),
        },
        ConfigEntry {
            key: "max_pending_events",
            value: json!(cfg.max_pending_events),
            source: config_source("max_pending_events"),
        },
        ConfigEntry {
            key: "reconcile_interval_secs",
            value: json!(cfg.reconcile_interval_secs),
            source: config_source("reconcile_interval_secs"),
        },
        ConfigEntry {
            key: "builtin_excludes_enabled",
            value: json!(cfg.builtin_excludes_enabled),
            source: config_source("builtin_excludes_enabled"),
        },
    ]
}

/// Plain string form of a JSON value for human tables.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
