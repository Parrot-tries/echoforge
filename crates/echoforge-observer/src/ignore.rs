//! Ignore rules with rule attribution (WP-009).
//!
//! Sources, in priority order:
//! 1. explicit workspace rules stored in `workspace_excludes` (`workspace`)
//! 2. rules from the read-only workspace file `.echoforgeignore` (`ignore_file`)
//! 3. safe built-in generated-directory names, when enabled (`builtin`)
//!
//! Internal exclusions (`.echoforgeignore` itself and the ECHOFORGE data
//! directory when it lives inside the workspace) are always applied.
//!
//! Pattern syntax (documented in docs/CLI_REFERENCE.md): blank lines and lines
//! starting with `#` are skipped; `!` negation is not supported; patterns use
//! forward slashes; a trailing `/` matches directories only; a leading `/` or
//! any internal slash anchors the pattern to the workspace root; otherwise the
//! pattern matches a single path component at any depth; `*` matches within a
//! segment, `**` matches across segments, `?` matches one non-slash character.

use crate::error::ObserverError;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub const IGNORE_FILE_NAME: &str = ".echoforgeignore";
pub const MAX_IGNORE_FILE_BYTES: usize = 64 * 1024;
pub const MAX_IGNORE_FILE_RULES: usize = 512;
pub const MAX_PATTERN_CHARS: usize = 256;
const MAX_RELATIVE_PATH_CHARS: usize = 4096;

const BUILTIN_DIRECTORIES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".tox",
    ".cache",
    "coverage",
];

/// Where an exclusion decision came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSource {
    Workspace,
    IgnoreFile,
    Builtin,
    Internal,
}

impl RuleSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::IgnoreFile => "ignore_file",
            Self::Builtin => "builtin",
            Self::Internal => "internal",
        }
    }
}

/// Which rule excluded a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExclusionDecision {
    pub source: RuleSource,
    pub pattern: String,
}

impl ExclusionDecision {
    pub fn describe(&self) -> String {
        format!("{} rule '{}'", self.source.as_str(), self.pattern)
    }
}

/// Safe built-in generated-directory names.
pub fn builtin_directory_names() -> &'static [&'static str] {
    BUILTIN_DIRECTORIES
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CompiledRule {
    source: RuleSource,
    display: String,
    body: String,
    dir_only: bool,
    root_relative: bool,
}

impl CompiledRule {
    fn matches_path(&self, relative_path: &str, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        if self.root_relative {
            glob_match(&self.body, relative_path)
        } else {
            let base = relative_path.rsplit('/').next().unwrap_or(relative_path);
            glob_match(&self.body, base)
        }
    }
}

fn compile(raw: &str, source: RuleSource) -> Result<CompiledRule, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("the pattern is empty".to_string());
    }
    if trimmed.chars().count() > MAX_PATTERN_CHARS {
        return Err(format!(
            "the pattern is longer than {MAX_PATTERN_CHARS} characters"
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err("the pattern contains control characters".to_string());
    }
    if trimmed.starts_with('!') {
        return Err("negation with '!' is not supported".to_string());
    }
    if trimmed.contains('\\') {
        return Err("use forward slashes '/' in patterns".to_string());
    }
    let (dir_only, without_trailing) = match trimmed.strip_suffix('/') {
        Some(rest) => (true, rest),
        None => (false, trimmed),
    };
    if without_trailing.is_empty() {
        return Err("the pattern has no path after '/'".to_string());
    }
    let (leading_anchor, without_leading) = match without_trailing.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, without_trailing),
    };
    if without_leading.is_empty() {
        return Err("the pattern has no path after '/'".to_string());
    }
    if without_leading
        .split('/')
        .any(|part| part.is_empty() || part == ".." || part == ".")
    {
        return Err("empty, '.' and '..' path segments are not allowed".to_string());
    }
    let display = trimmed.to_string();
    let root_relative = leading_anchor || without_leading.contains('/');
    Ok(CompiledRule {
        source,
        display,
        body: without_leading.to_string(),
        dir_only,
        root_relative,
    })
}

/// Validate a user-supplied pattern and return its trimmed form.
pub fn validate_pattern(raw: &str) -> Result<String, String> {
    compile(raw, RuleSource::Workspace)?;
    Ok(raw.trim().to_string())
}

/// Wildcard match. `?` never matches `/`; `*` matches inside one segment;
/// `**` matches across segments including `/`.
pub(crate) fn glob_match(pattern: &str, text: &str) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    if t.len() > MAX_RELATIVE_PATH_CHARS {
        return false;
    }
    let mut memo: HashMap<(usize, usize), bool> = HashMap::new();
    fn go(
        p: &[char],
        t: &[char],
        pi: usize,
        ti: usize,
        memo: &mut HashMap<(usize, usize), bool>,
    ) -> bool {
        if let Some(cached) = memo.get(&(pi, ti)) {
            return *cached;
        }
        let result = if pi == p.len() {
            ti == t.len()
        } else if p[pi] == '*' {
            let globstar = pi + 1 < p.len() && p[pi + 1] == '*';
            if globstar {
                let next = pi + 2;
                if next == p.len() {
                    true
                } else {
                    (ti..=t.len()).any(|k| go(p, t, next, k, memo))
                }
            } else {
                let mut k = ti;
                loop {
                    if go(p, t, pi + 1, k, memo) {
                        break true;
                    }
                    if k == t.len() || t[k] == '/' {
                        break false;
                    }
                    k += 1;
                }
            }
        } else if ti == t.len() {
            false
        } else if p[pi] == '?' {
            t[ti] != '/' && go(p, t, pi + 1, ti + 1, memo)
        } else {
            p[pi] == t[ti] && go(p, t, pi + 1, ti + 1, memo)
        };
        memo.insert((pi, ti), result);
        result
    }
    go(&p, &t, 0, 0, &mut memo)
}

/// Bounded read of `IGNORE_FILE_NAME` from the workspace root. Never writes.
#[derive(Debug, Clone, Default)]
pub struct IgnoreFileContent {
    pub exists: bool,
    pub raw: Option<String>,
    pub truncated: bool,
    pub warnings: Vec<String>,
}

pub fn read_ignore_file(root: &Path) -> IgnoreFileContent {
    let path = root.join(IGNORE_FILE_NAME);
    let mut content = IgnoreFileContent::default();
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return content,
        Err(err) => {
            content.exists = true;
            content
                .warnings
                .push(format!("cannot read {IGNORE_FILE_NAME}: {err}"));
            return content;
        }
    };
    if !metadata.is_file() {
        content.exists = true;
        content
            .warnings
            .push(format!("{IGNORE_FILE_NAME} is not a regular file; ignored"));
        return content;
    }
    content.exists = true;
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(err) => {
            content
                .warnings
                .push(format!("cannot open {IGNORE_FILE_NAME}: {err}"));
            return content;
        }
    };
    let mut bytes = Vec::new();
    if let Err(err) = file
        .take((MAX_IGNORE_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
    {
        content
            .warnings
            .push(format!("cannot read {IGNORE_FILE_NAME}: {err}"));
        return content;
    }
    if bytes.len() > MAX_IGNORE_FILE_BYTES {
        bytes.truncate(MAX_IGNORE_FILE_BYTES);
        if let Some(last_newline) = bytes.iter().rposition(|byte| *byte == b'\n') {
            bytes.truncate(last_newline + 1);
        }
        content.truncated = true;
        content.warnings.push(format!(
            "{IGNORE_FILE_NAME} is larger than {MAX_IGNORE_FILE_BYTES} bytes; rules after the limit were ignored"
        ));
    }
    match String::from_utf8(bytes) {
        Ok(text) => content.raw = Some(text),
        Err(_) => content
            .warnings
            .push(format!("{IGNORE_FILE_NAME} is not valid UTF-8; ignored")),
    }
    content
}

/// Effective ignore rules with rule attribution.
#[derive(Debug, Clone)]
pub struct IgnoreRuleSet {
    rules: Vec<CompiledRule>,
    ignore_file_rules: Vec<String>,
    workspace_rules: Vec<String>,
    internal_files: Vec<String>,
    internal_dirs: Vec<String>,
    warnings: Vec<String>,
    builtin_enabled: bool,
    builtin_patterns: Vec<String>,
}

impl IgnoreRuleSet {
    /// Build the effective rule set. Invalid stored or file rules are skipped
    /// and reported in `warnings`, so one bad rule never disables the rest.
    pub fn build(
        builtin_enabled: bool,
        workspace_patterns: &[String],
        ignore_file_raw: Option<&str>,
        internal_dir: Option<String>,
    ) -> Self {
        let mut rules = Vec::new();
        let mut warnings = Vec::new();
        let mut workspace_rules = Vec::new();
        for pattern in workspace_patterns {
            match compile(pattern, RuleSource::Workspace) {
                Ok(rule) => {
                    workspace_rules.push(rule.display.clone());
                    rules.push(rule);
                }
                Err(reason) => {
                    warnings.push(format!("workspace rule '{pattern}' ignored: {reason}"))
                }
            }
        }
        let mut ignore_file_rules = Vec::new();
        if let Some(raw) = ignore_file_raw {
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if ignore_file_rules.len() >= MAX_IGNORE_FILE_RULES {
                    warnings.push(format!(
                        "{IGNORE_FILE_NAME} has more than {MAX_IGNORE_FILE_RULES} rules; extra rules were ignored"
                    ));
                    break;
                }
                match compile(trimmed, RuleSource::IgnoreFile) {
                    Ok(rule) => {
                        ignore_file_rules.push(rule.display.clone());
                        rules.push(rule);
                    }
                    Err(reason) => warnings.push(format!(
                        "{IGNORE_FILE_NAME} rule '{trimmed}' ignored: {reason}"
                    )),
                }
            }
        }
        let mut builtin_patterns = Vec::new();
        if builtin_enabled {
            for name in BUILTIN_DIRECTORIES {
                let pattern = format!("{name}/");
                if let Ok(rule) = compile(&pattern, RuleSource::Builtin) {
                    builtin_patterns.push(pattern);
                    rules.push(rule);
                }
            }
        }
        let ib = internal_dir
            .map(|dir| dir.trim_matches('/').to_string())
            .filter(|dir| !dir.is_empty());
        Self {
            rules,
            ignore_file_rules,
            workspace_rules,
            internal_files: vec![IGNORE_FILE_NAME.to_string()],
            internal_dirs: ib.into_iter().collect(),
            warnings,
            builtin_enabled,
            builtin_patterns,
        }
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn workspace_rules(&self) -> &[String] {
        &self.workspace_rules
    }

    pub fn ignore_file_rules(&self) -> &[String] {
        &self.ignore_file_rules
    }

    pub fn builtin_enabled(&self) -> bool {
        self.builtin_enabled
    }

    pub fn builtin_patterns(&self) -> &[String] {
        &self.builtin_patterns
    }

    pub fn internal_dirs(&self) -> &[String] {
        &self.internal_dirs
    }

    /// Decide whether a relative path is excluded. Ancestor directories are
    /// checked too, so a rule for a directory excludes everything inside it.
    pub fn decide(&self, relative_path: &str, is_dir: bool) -> Option<ExclusionDecision> {
        let path = relative_path.trim_matches('/');
        if path.is_empty() {
            return None;
        }
        for file in &self.internal_files {
            if path == file {
                return Some(ExclusionDecision {
                    source: RuleSource::Internal,
                    pattern: file.clone(),
                });
            }
        }
        for dir in &self.internal_dirs {
            if path == dir || path.starts_with(&format!("{dir}/")) {
                return Some(ExclusionDecision {
                    source: RuleSource::Internal,
                    pattern: format!("{dir}/"),
                });
            }
        }
        let components: Vec<&str> = path.split('/').collect();
        for rule in &self.rules {
            if rule.matches_path(path, is_dir) {
                return Some(ExclusionDecision {
                    source: rule.source,
                    pattern: rule.display.clone(),
                });
            }
            for end in 1..components.len() {
                let ancestor = &components[..end];
                let ancestor_path = ancestor.join("/");
                if rule.matches_path(&ancestor_path, true) {
                    return Some(ExclusionDecision {
                        source: rule.source,
                        pattern: rule.display.clone(),
                    });
                }
            }
        }
        None
    }

    /// Decide when the entry type is unknown (for example on a delete event).
    /// Conservative: excluded when either a directory or a file interpretation
    /// matches.
    pub fn decide_unknown(&self, relative_path: &str) -> Option<ExclusionDecision> {
        self.decide(relative_path, false)
            .or_else(|| self.decide(relative_path, true))
    }
}

/// Validate and compile observer input from app layers.
pub fn check_pattern(pattern: &str) -> Result<(), ObserverError> {
    validate_pattern(pattern)
        .map(|_| ())
        .map_err(|reason| ObserverError::InvalidPattern {
            pattern: pattern.to_string(),
            reason,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn rules() -> IgnoreRuleSet {
        IgnoreRuleSet::build(
            true,
            &[
                "*.tmp".to_string(),
                "build/".to_string(),
                "/root.txt".to_string(),
            ],
            Some("*.log\nsecret/\n# comment\n"),
            None,
        )
    }

    #[test]
    fn validates_and_normalises_patterns() {
        assert_eq!(validate_pattern("  *.tmp  ").unwrap(), "*.tmp");
        assert_eq!(validate_pattern("/build/").unwrap(), "/build/");
        for bad in ["", "   ", "!keep", "a\\b", "../x", "a//b", "/", "a/./b"] {
            assert!(validate_pattern(bad).is_err(), "{bad}");
        }
        let long = "a".repeat(MAX_PATTERN_CHARS + 1);
        assert!(validate_pattern(&long).is_err());
    }

    #[test]
    fn glob_matches_segments_and_globstar() {
        assert!(glob_match("*.log", "debug.log"));
        assert!(!glob_match("*.log", "a/debug.log"));
        assert!(glob_match("**/*.log", "a/b/debug.log"));
        assert!(glob_match("a/?/c", "a/b/c"));
        assert!(!glob_match("a/?/c", "a/xy/c"));
        assert!(!glob_match("*", "a/b"));
    }

    #[test]
    fn attributes_each_rule_source() {
        let rules = rules();
        let tmp = rules.decide("src/notes.tmp", false).unwrap();
        assert_eq!(tmp.source, RuleSource::Workspace);
        assert_eq!(tmp.pattern, "*.tmp");
        let log = rules.decide("logs/debug.log", false).unwrap();
        assert_eq!(log.source, RuleSource::IgnoreFile);
        let builtin = rules.decide("node_modules/pkg/index.js", false).unwrap();
        assert_eq!(builtin.source, RuleSource::Builtin);
        assert_eq!(builtin.pattern, "node_modules/");
        let anchored = rules.decide("root.txt", false).unwrap();
        assert_eq!(anchored.pattern, "/root.txt");
        assert!(rules.decide("sub/root.txt", false).is_none());
        assert!(rules.decide("src/main.rs", false).is_none());
    }

    #[test]
    fn directory_rules_exclude_descendants_but_not_files_of_that_name() {
        let rules = IgnoreRuleSet::build(true, &["cache/".to_string()], None, None);
        assert!(rules.decide("cache", true).is_some());
        assert!(rules.decide("cache/a/b.txt", false).is_some());
        assert!(rules.decide("cache", false).is_none());
        assert!(rules.decide("src/cache.txt", false).is_none());
    }

    #[test]
    fn ignore_file_and_internal_rules_are_applied() {
        let content = read_ignore_file(std::path::Path::new("."));
        assert!(
            !content.exists,
            "synthetic tests never use a real workspace"
        );
        let rules = IgnoreRuleSet::build(
            false,
            &[],
            Some("bad\\pattern\nvalid.keep\n"),
            Some("data/store".to_string()),
        );
        assert!(!rules.warnings().is_empty());
        assert!(rules.decide(".echoforgeignore", false).is_some());
        assert!(rules.decide("data/store", true).is_some());
        assert!(rules.decide("data/store/echoforge.db", false).is_some());
        assert!(rules.decide("vendor/valid.keep", false).is_some());
        assert!(
            rules.decide("node_modules/x.js", false).is_none(),
            "builtin excludes are off"
        );
        assert_eq!(rules.ignore_file_rules(), ["valid.keep"]);
    }

    #[test]
    fn ignore_file_reader_is_bounded_and_read_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(IGNORE_FILE_NAME), "*.log\n# note\n\n").unwrap();
        let content = read_ignore_file(dir.path());
        assert!(content.exists);
        assert!(!content.truncated);
        assert_eq!(content.raw.as_deref(), Some("*.log\n# note\n\n"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(IGNORE_FILE_NAME)).unwrap(),
            "*.log\n# note\n\n"
        );
    }

    proptest! {
        #[test]
        fn decide_never_panics_for_arbitrary_paths(path in ".{0,120}", is_dir in any::<bool>()) {
            let rules = IgnoreRuleSet::build(true, &["*.tmp".to_string(), "build/".to_string()], Some("**/*.log\n"), None);
            let _ = rules.decide(&path, is_dir);
            let _ = rules.decide_unknown(&path);
        }
    }
}
