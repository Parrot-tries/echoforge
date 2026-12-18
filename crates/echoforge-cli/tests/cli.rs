//! End-to-end tests for the ECHOFORGE binary.
//!
//! Each test uses a fresh temporary data directory through ECHOFORGE_HOME and
//! synthetic workspace directories under a temporary directory. The owner's
//! real workspace is never used as test data; the only real home-directory
//! interaction is the safety check that must refuse the home directory.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_echoforge"))
}

fn run_with_home(home: &Path, args: &[&str]) -> std::process::Output {
    binary()
        .env("ECHOFORGE_HOME", home)
        .env_remove("ECHOFORGE_LOG")
        .args(args)
        .output()
        .expect("failed to run echoforge")
}

fn json_with_home(home: &Path, args: &[&str]) -> (i32, Value) {
    let mut full_args = vec!["--json"];
    full_args.extend_from_slice(args);
    let output = run_with_home(home, &full_args);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let value: Value = serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!("invalid JSON ({err}) for args {args:?}\nstdout: {stdout}\nstderr: {stderr}")
    });
    (output.status.code().unwrap_or(-1), value)
}

fn init_store(home: &Path) {
    let (code, value) = json_with_home(home, &["init"]);
    assert_eq!(code, 0, "init failed: {value}");
}

fn add_args(path: &Path, name: &str, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "workspace".to_string(),
        "add".to_string(),
        path.to_string_lossy().into_owned(),
        "--name".to_string(),
        name.to_string(),
    ];
    for item in extra {
        args.push((*item).to_string());
    }
    args
}

fn refs(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

fn real_home() -> Option<PathBuf> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn make_workspace_dir(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/main.txt"), "fn main() {}\n").unwrap();
    dir
}

#[test]
fn init_is_idempotent_and_reports_state() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");

    let (code, value) = json_with_home(&home, &["init"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["ok"], true);
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["command"], "init");
    let data = &value["data"];
    assert_eq!(data["config_created"], true);
    assert_eq!(data["database_created"], true);
    assert_eq!(data["data_model_version"], 1);
    assert_eq!(data["data_dir_source"], "env:ECHOFORGE_HOME");
    assert_eq!(data["data_dir"].as_str().unwrap(), home.to_string_lossy());
    assert!(home.join("config.toml").is_file());
    assert!(home.join("echoforge.db").is_file());

    let (code, value) = json_with_home(&home, &["init"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["config_created"], false);
    assert_eq!(value["data"]["database_created"], false);

    let output = run_with_home(&home, &["init"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("ECHOFORGE data directory ready."),
        "{stdout}"
    );
    assert!(stdout.contains("Next steps:"), "{stdout}");
}

#[test]
fn data_dir_flag_overrides_environment() {
    let temp = tempfile::tempdir().unwrap();
    let env_home = temp.path().join("from-env");
    let flag_dir = temp.path().join("from-flag");
    let flag_text = flag_dir.to_string_lossy().into_owned();

    let (code, value) = json_with_home(&env_home, &["--data-dir", &flag_text, "init"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["data_dir"].as_str().unwrap(), flag_text);
    assert_eq!(value["data"]["data_dir_source"], "flag:--data-dir");
    assert!(flag_dir.is_dir());
    assert!(!env_home.exists());
}

#[test]
fn workspace_lifecycle_end_to_end() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let project = make_workspace_dir(temp.path(), "project-alpha");
    let marker_path = project.join("src/main.txt");

    let args = add_args(&project, "Alpha Project", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "workspace.add");
    let workspace = &value["data"]["workspace"];
    let id = workspace["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("ws_"), "{id}");
    assert_eq!(workspace["name"], "Alpha Project");
    assert_eq!(workspace["status"], "active");
    assert_eq!(workspace["scope"]["filesystem_events"], true);
    assert_eq!(workspace["scope"]["metadata"], true);
    assert_eq!(workspace["scope"]["content_hash"], false);
    assert_eq!(
        workspace["path"]["display"].as_str().unwrap(),
        project.to_string_lossy()
    );
    assert!(workspace["path"]["canonical"].is_string());
    assert!(workspace["path"].get("identity_key").is_none());
    let consent_at = workspace["consent_granted_at"].as_str().unwrap();
    assert!(consent_at.ends_with('Z'), "{consent_at}");

    let (code, value) = json_with_home(&home, &["workspace", "list"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "workspace.list");
    let listed = value["data"]["workspaces"].as_array().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], id);

    let (code, value) = json_with_home(&home, &["workspace", "pause", &id]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "workspace.pause");
    assert_eq!(value["data"]["workspace"]["status"], "paused");
    assert!(value["data"]["workspace"]["paused_at"].is_string());

    let (code, value) = json_with_home(&home, &["workspace", "pause", &id]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_workspace_transition");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("already paused"));

    let (code, value) = json_with_home(&home, &["workspace", "resume", &id]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "workspace.resume");
    assert_eq!(value["data"]["workspace"]["status"], "active");
    assert!(value["data"]["workspace"]["paused_at"].is_null());

    let (code, value) = json_with_home(&home, &["workspace", "resume", &id]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "invalid_workspace_transition");

    let (code, value) = json_with_home(&home, &["workspace", "show", &id]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "workspace.show");
    assert_eq!(value["data"]["workspace"]["id"], id);

    let (code, value) = json_with_home(&home, &["workspace", "forget", &id]);
    assert_eq!(code, 5, "{value}");
    assert_eq!(value["error"]["code"], "confirmation_required");
    assert!(value["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("--confirm"));

    let (_, value) = json_with_home(&home, &["workspace", "list"]);
    assert_eq!(value["data"]["workspaces"].as_array().unwrap().len(), 1);

    let (code, value) = json_with_home(&home, &["workspace", "forget", &id, "--confirm"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "workspace.forget");
    assert_eq!(value["data"]["forgotten"]["id"], id);
    assert_eq!(value["data"]["exclusions_removed"], 0);
    assert_eq!(
        fs::read_to_string(&marker_path).unwrap(),
        "fn main() {}\n",
        "forgetting must never touch workspace files"
    );

    let (code, value) = json_with_home(&home, &["workspace", "list"]);
    assert_eq!(code, 0);
    assert!(value["data"]["workspaces"].as_array().unwrap().is_empty());

    let output = run_with_home(&home, &["workspace", "list"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("No workspaces enrolled."));
}

#[test]
fn consent_is_required_and_content_hash_is_a_separate_opt_in() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let project = make_workspace_dir(temp.path(), "project-consent");

    let args = add_args(&project, "No Consent", &[]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 5, "{value}");
    assert_eq!(value["error"]["code"], "consent_required");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("consent"));
    assert!(value["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("--consent"));

    let args = add_args(&project, "Hash Without Consent", &["--content-hash"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 5, "{value}");
    assert_eq!(value["error"]["code"], "consent_required");

    let (_, value) = json_with_home(&home, &["workspace", "list"]);
    assert!(value["data"]["workspaces"].as_array().unwrap().is_empty());

    let args = add_args(&project, "Hash Opt In", &["--consent", "--content-hash"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");
    let scope = &value["data"]["workspace"]["scope"];
    assert_eq!(scope["filesystem_events"], true);
    assert_eq!(scope["metadata"], true);
    assert_eq!(scope["content_hash"], true);
}

#[test]
fn rejects_unsafe_roots_duplicates_and_bad_input() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);

    #[cfg(windows)]
    let root = PathBuf::from(r"C:\");
    #[cfg(not(windows))]
    let root = PathBuf::from("/");
    if root.exists() {
        let args = add_args(&root, "Root", &["--consent"]);
        let (code, value) = json_with_home(&home, &refs(&args));
        assert_eq!(code, 1, "{value}");
        assert_eq!(value["error"]["code"], "unsafe_root");
        assert!(value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("filesystem root"));
    }

    if let Some(real_home) = real_home().filter(|path| path.is_dir()) {
        let args = add_args(&real_home, "Home", &["--consent"]);
        let (code, value) = json_with_home(&home, &refs(&args));
        assert_eq!(code, 1, "{value}");
        assert_eq!(value["error"]["code"], "unsafe_root");
        assert!(value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("home directory"));

        if let Some(parent) = real_home
            .parent()
            .filter(|parent| parent.is_dir() && parent.parent().is_some())
        {
            let args = add_args(parent, "Home Parent", &["--consent"]);
            let (code, value) = json_with_home(&home, &refs(&args));
            assert_eq!(code, 1, "{value}");
            assert_eq!(value["error"]["code"], "unsafe_root");
            assert!(value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("home directory"));
        }
    }

    let file_path = temp.path().join("not-a-directory.txt");
    fs::write(&file_path, "x").unwrap();
    let args = add_args(&file_path, "File", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "path_not_directory");

    let missing = temp.path().join("does-not-exist");
    let args = add_args(&missing, "Missing", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "path_missing");

    let dir_a = make_workspace_dir(temp.path(), "dir-a");
    let dir_b = make_workspace_dir(temp.path(), "dir-b");

    let args = add_args(&dir_a, "   ", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "invalid_workspace_name");

    let args = add_args(&dir_a, "Alpha", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");
    let existing_id = value["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let args = add_args(&dir_a, "Different Name", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "duplicate_workspace_path");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains(&existing_id));

    let args = add_args(&dir_b, "alpha", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "duplicate_workspace_name");

    let (_, value) = json_with_home(&home, &["workspace", "list"]);
    assert_eq!(value["data"]["workspaces"].as_array().unwrap().len(), 1);
}

#[test]
fn workspace_references_resolve_by_id_name_and_unique_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let dir_a = make_workspace_dir(temp.path(), "ref-a");
    let dir_b = make_workspace_dir(temp.path(), "ref-b");

    let args = add_args(&dir_a, "Alpha", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");
    let id_a = value["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let args = add_args(&dir_b, "Beta", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");
    let id_b = value["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (code, value) = json_with_home(&home, &["workspace", "show", "ALPHA"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["workspace"]["id"], id_a);

    let (code, value) = json_with_home(&home, &["workspace", "show", &id_b]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["workspace"]["id"], id_b);

    let common = id_a
        .chars()
        .zip(id_b.chars())
        .take_while(|(left, right)| left == right)
        .count();
    let prefix = &id_a[..=common];
    assert!(prefix.len() > "ws_".len(), "prefix too short: {prefix}");
    let (code, value) = json_with_home(&home, &["workspace", "show", prefix]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["workspace"]["id"], id_a);

    let (code, value) = json_with_home(&home, &["workspace", "show", "ws_"]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["error"]["code"], "ambiguous_workspace");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&id_a) && message.contains(&id_b),
        "{message}"
    );

    let (code, value) = json_with_home(&home, &["workspace", "show", "gamma"]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["error"]["code"], "workspace_not_found");
    assert!(value["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("workspace list"));
}

#[test]
fn health_reports_real_state_and_does_not_pretend_to_observe() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let dir_a = make_workspace_dir(temp.path(), "health-a");
    let dir_b = make_workspace_dir(temp.path(), "health-b");

    let args = add_args(&dir_a, "Health A", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");
    let id_b = {
        let args = add_args(&dir_b, "Health B", &["--consent"]);
        let (code, value) = json_with_home(&home, &refs(&args));
        assert_eq!(code, 0, "{value}");
        value["data"]["workspace"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (code, _) = json_with_home(&home, &["workspace", "pause", &id_b]);
    assert_eq!(code, 0);

    let (code, value) = json_with_home(&home, &["health"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "health");
    let report = &value["data"];
    assert_eq!(report["status"], "ok");
    assert_eq!(report["summary"]["failure"], 0);
    assert!(report["summary"]["skipped"].as_u64().unwrap() >= 1);
    assert_eq!(report["workspaces"]["total"], 2);
    assert_eq!(report["workspaces"]["active"], 1);
    assert_eq!(report["workspaces"]["paused"], 1);
    assert_eq!(report["data_model_version"], "1");
    assert_eq!(report["observer"]["status"], "not_available");
    assert!(report["database_size_bytes"].as_u64().unwrap() > 0);
    let checks = report["checks"].as_array().unwrap();
    let observer = checks
        .iter()
        .find(|check| check["name"] == "observer")
        .expect("observer check missing");
    assert_eq!(observer["status"], "skipped");
    assert!(checks
        .iter()
        .any(|check| check["name"] == "database_quick_check" && check["status"] == "ok"));

    let output = run_with_home(&home, &["health"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("ECHOFORGE health: ok"), "{stdout}");
    assert!(stdout.contains("Summary:"), "{stdout}");
}

#[test]
fn doctor_handles_uninitialized_healthy_and_broken_config() {
    let temp = tempfile::tempdir().unwrap();

    // Uninitialized directory: doctor still returns a structured report.
    let missing_home = temp.path().join("missing-store");
    let (code, value) = json_with_home(&missing_home, &["doctor"]);
    assert_eq!(code, 1, "{value}");
    let report = &value["data"];
    assert_eq!(report["status"], "failure");
    let check_named = |name: &str| -> &Value {
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["name"] == name)
            .unwrap_or_else(|| panic!("check {name} missing: {report}"))
    };
    assert_eq!(check_named("data_directory")["status"], "failure");
    assert_eq!(check_named("configuration")["status"], "failure");
    assert!(check_named("configuration")["remediation"].is_string());
    assert_eq!(check_named("database")["status"], "failure");

    // Healthy store.
    let home = temp.path().join("store");
    init_store(&home);
    let (code, value) = json_with_home(&home, &["doctor"]);
    assert_eq!(code, 0, "{value}");
    let report = &value["data"];
    assert_eq!(report["status"], "ok");
    assert!(report["summary"]["failure"] == 0);
    let checks = report["checks"].as_array().unwrap();
    assert!(checks
        .iter()
        .any(|check| check["name"] == "database_integrity" && check["status"] == "ok"));
    assert!(checks
        .iter()
        .any(|check| check["name"] == "configuration" && check["status"] == "ok"));
    assert!(checks
        .iter()
        .any(|check| check["name"] == "observer" && check["status"] == "skipped"));

    let output = run_with_home(&home, &["doctor"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("ECHOFORGE doctor: ok"));

    // Broken configuration: doctor reports it and still checks the database.
    fs::write(home.join("config.toml"), "mystery_key = true\n").unwrap();
    let (code, value) = json_with_home(&home, &["doctor"]);
    assert_eq!(code, 1, "{value}");
    let report = &value["data"];
    assert_eq!(report["status"], "failure");
    let checks = report["checks"].as_array().unwrap();
    let configuration = checks
        .iter()
        .find(|check| check["name"] == "configuration")
        .unwrap();
    assert_eq!(configuration["status"], "failure");
    assert!(configuration["remediation"].is_string());
    let integrity = checks
        .iter()
        .find(|check| check["name"] == "database_integrity")
        .unwrap();
    assert_eq!(integrity["status"], "ok");

    // Normal commands refuse the broken configuration with a typed error.
    let (code, value) = json_with_home(&home, &["health"]);
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "invalid_config_file");
    assert!(value["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("echoforge init"));

    // Recovery: a valid config makes doctor pass again without touching data.
    fs::write(home.join("config.toml"), "config_version = 1\n").unwrap();
    let (code, value) = json_with_home(&home, &["doctor"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["status"], "ok");
}

#[test]
fn config_show_reports_values_and_sources() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);

    let (code, value) = json_with_home(&home, &["config", "show"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "config.show");
    let data = &value["data"];
    assert_eq!(data["data_dir_source"], "env:ECHOFORGE_HOME");
    let entries = data["entries"].as_array().unwrap();
    let entry = |key: &str| -> &Value {
        entries
            .iter()
            .find(|item| item["key"] == key)
            .unwrap_or_else(|| panic!("entry {key} missing"))
    };
    assert_eq!(entry("data_dir")["source"], "env:ECHOFORGE_HOME");
    assert_eq!(entry("max_pending_events")["value"], 4096);
    // `init` writes every default explicitly, so the file is the source.
    assert_eq!(entry("max_pending_events")["source"], "config_file");
    assert_eq!(entry("reconcile_interval_secs")["source"], "config_file");

    fs::write(
        home.join("config.toml"),
        "config_version = 1\nmax_pending_events = 256\n",
    )
    .unwrap();
    let (code, value) = json_with_home(&home, &["config", "show"]);
    assert_eq!(code, 0, "{value}");
    let entries = value["data"]["entries"].as_array().unwrap();
    let entry = |key: &str| -> &Value {
        entries
            .iter()
            .find(|item| item["key"] == key)
            .unwrap_or_else(|| panic!("entry {key} missing"))
    };
    assert_eq!(entry("max_pending_events")["value"], 256);
    assert_eq!(entry("max_pending_events")["source"], "config_file");
    assert_eq!(entry("reconcile_interval_secs")["source"], "default");

    let output = run_with_home(&home, &["config", "show"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("SETTING"), "{stdout}");
    assert!(stdout.contains("max_pending_events"), "{stdout}");
    assert!(stdout.contains("config_file"), "{stdout}");
}

#[test]
fn unavailable_commands_are_honest_and_change_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let missing_home = temp.path().join("not-created");
    let snapshot_id = "ws_00000000000000000000000000000000";

    let commands: &[&[&str]] = &[
        &["observe", "start", snapshot_id],
        &["observe", "status"],
        &["observe", "stop"],
        &["timeline", "--workspace", snapshot_id, "--limit", "10"],
        &["snapshot", "create", snapshot_id],
        &["snapshot", "compare", "snap-a", "snap-b"],
        &["drift", "scan", snapshot_id],
        &[
            "graph",
            "explore",
            snapshot_id,
            "--depth",
            "2",
            "--limit",
            "10",
        ],
        &["search", "keyboard", "--limit", "10"],
        &["backup", "create"],
        &["backup", "verify", "some/backup/path"],
        &["tui"],
    ];

    for args in commands {
        let (code, value) = json_with_home(&missing_home, args);
        assert_eq!(code, 6, "args {args:?} returned {value}");
        assert_eq!(value["ok"], false, "args {args:?}");
        assert_eq!(value["error"]["code"], "unavailable", "args {args:?}");
        let message = value["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("not available"),
            "args {args:?}: {message}"
        );
        assert!(value["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("Nothing was changed"));
    }
    assert!(
        !missing_home.exists(),
        "unavailable commands must not create a data directory"
    );

    let output = run_with_home(&missing_home, &["observe", "status"]);
    assert_eq!(output.status.code(), Some(6));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not available"), "{stderr}");
    assert!(stderr.contains("hint:"), "{stderr}");
}

#[test]
fn errors_are_clear_for_uninitialized_store_and_missing_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let missing_home = temp.path().join("missing-store");

    let output = run_with_home(&missing_home, &["workspace", "list"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("error:"), "{stderr}");
    assert!(stderr.contains("not initialized"), "{stderr}");
    assert!(
        stderr.contains("hint:") && stderr.contains("echoforge init"),
        "{stderr}"
    );
    assert!(output.stdout.is_empty());

    let home = temp.path().join("store");
    init_store(&home);
    let output = run_with_home(&home, &["workspace", "show", "nope"]);
    assert_eq!(output.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no workspace matches 'nope'"), "{stderr}");
    assert!(stderr.contains("workspace list"), "{stderr}");
}
