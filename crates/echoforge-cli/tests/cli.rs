//! End-to-end tests for the ECHOFORGE binary.
//!
//! Each test uses a fresh temporary data directory through ECHOFORGE_HOME and
//! synthetic workspace directories under a temporary directory. The owner's
//! real workspace is never used as test data; the only real home-directory
//! interaction is the safety check that must refuse the home directory.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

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

fn spawn_observer(home: &Path, reference: &str) -> Child {
    binary()
        .env("ECHOFORGE_HOME", home)
        .env_remove("ECHOFORGE_LOG")
        .args(["--json", "observe", "start", reference])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn observer")
}

fn wait_for_observer<F>(home: &Path, what: &str, timeout: Duration, predicate: F) -> Value
where
    F: Fn(&Value) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut last = Value::Null;
    loop {
        let (code, value) = json_with_home(home, &["observe", "status"]);
        if code == 0 {
            if predicate(&value) {
                return value;
            }
            last = value;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for {what}; last status: {last}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_child(mut child: Child, timeout: Duration) -> Output {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait().expect("try_wait failed") {
            Some(_) => return child.wait_with_output().expect("wait_with_output failed"),
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                panic!("observer child did not exit in time");
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn parse_json_output(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    serde_json::from_str(&stdout)
        .unwrap_or_else(|err| panic!("invalid JSON ({err})\nstdout: {stdout}\nstderr: {stderr}"))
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
    assert_eq!(data["data_model_version"], 2);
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
    assert_eq!(report["summary"]["skipped"], 0);
    assert_eq!(report["workspaces"]["total"], 2);
    assert_eq!(report["workspaces"]["active"], 1);
    assert_eq!(report["workspaces"]["paused"], 1);
    assert_eq!(report["data_model_version"], "2");
    assert_eq!(report["observer"]["status"], "not_running");
    assert!(report["observer"]["detail"]
        .as_str()
        .unwrap()
        .contains("no observer is running"));
    assert!(report["database_size_bytes"].as_u64().unwrap() > 0);
    let checks = report["checks"].as_array().unwrap();
    let observer = checks
        .iter()
        .find(|check| check["name"] == "observer")
        .expect("observer check missing");
    assert_eq!(observer["status"], "ok");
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
        .any(|check| check["name"] == "observer" && check["status"] == "ok"));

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
fn backup_create_and_verify_with_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let project = make_workspace_dir(temp.path(), "backup-workspace");
    let args = add_args(&project, "Backup Alpha", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");

    // backup create requires an initialized store and does not create one.
    let missing = temp.path().join("not-initialized");
    let (code, value) = json_with_home(&missing, &["backup", "create"]);
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "not_initialized");
    assert!(!missing.exists());

    // Help no longer marks backup as unavailable.
    let output = run_with_home(&home, &["backup", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(!help.contains("unavailable"), "{help}");
    assert!(help.contains("create") && help.contains("verify"), "{help}");
    let output = run_with_home(&home, &["backup", "create", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("--output"), "{help}");
    assert!(!help.contains("unavailable"), "{help}");

    // Default destination: inside <data-dir>/backups.
    let (code, value) = json_with_home(&home, &["backup", "create"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "backup.create");
    let default_backup = &value["data"]["backup"];
    let default_db = PathBuf::from(default_backup["database_path"].as_str().unwrap());
    let default_manifest = PathBuf::from(default_backup["manifest_path"].as_str().unwrap());
    assert!(
        default_db.starts_with(home.join("backups")),
        "{}",
        default_db.display()
    );
    assert_eq!(
        default_db.extension().and_then(|ext| ext.to_str()),
        Some("db")
    );
    assert_eq!(
        default_manifest,
        PathBuf::from(format!("{}.manifest.json", default_db.display()))
    );
    assert!(default_db.is_file());
    assert!(default_manifest.is_file());

    let manifest = &default_backup["manifest"];
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["echoforge_version"], "0.1.0");
    assert_eq!(manifest["data_model_version"], "2");
    let created_at = manifest["created_at"].as_str().unwrap();
    assert!(created_at.ends_with('Z'), "{created_at}");
    let integrity = &manifest["integrity"];
    let sha256 = integrity["sha256"].as_str().unwrap();
    assert_eq!(sha256.len(), 64, "{sha256}");
    assert!(
        sha256
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch.is_ascii_lowercase() && ch.is_ascii_hexdigit()),
        "{sha256}"
    );
    assert!(integrity["size_bytes"].as_u64().unwrap() > 0);
    assert_eq!(
        integrity["size_bytes"].as_u64().unwrap(),
        fs::metadata(&default_db).unwrap().len()
    );
    assert_eq!(integrity["integrity_check"], "ok");
    assert_eq!(integrity["foreign_key_violations"], 0);
    assert_eq!(integrity["migrations_applied"], 2);
    assert_eq!(integrity["row_counts"]["workspaces"], 1);
    assert_eq!(integrity["row_counts"]["workspace_excludes"], 0);
    assert_eq!(integrity["row_counts"]["meta"], 1);
    assert_eq!(integrity["row_counts"]["_sqlx_migrations"], 2);
    for table in [
        "observer_sessions",
        "events",
        "observed_files",
        "observation_checkpoints",
        "observation_gaps",
    ] {
        assert_eq!(integrity["row_counts"][table], 0, "table {table}");
    }

    // The manifest on disk is exactly what the command reported.
    let on_disk: Value =
        serde_json::from_str(&fs::read_to_string(&default_manifest).unwrap()).unwrap();
    assert_eq!(&on_disk, manifest);
    // Only the two final files exist: no temporary files were left behind.
    assert_eq!(fs::read_dir(home.join("backups")).unwrap().count(), 2);

    // Verify by database path and by manifest path; files are not modified.
    let db_text = default_db.to_string_lossy().into_owned();
    let manifest_text = default_manifest.to_string_lossy().into_owned();
    let db_bytes_before = fs::read(&default_db).unwrap();
    let (code, value) = json_with_home(&home, &["backup", "verify", &db_text]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "backup.verify");
    let verified = &value["data"]["backup"];
    assert_eq!(verified["verified"], true);
    assert_eq!(verified["database_path"], default_backup["database_path"]);
    assert_eq!(verified["manifest_path"], default_backup["manifest_path"]);
    assert_eq!(verified["manifest"], default_backup["manifest"]);

    let (code, value) = json_with_home(&home, &["backup", "verify", &manifest_text]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["backup"]["verified"], true);
    assert_eq!(
        value["data"]["backup"]["database_path"],
        default_backup["database_path"]
    );
    assert_eq!(fs::read(&default_db).unwrap(), db_bytes_before);
    assert!(!PathBuf::from(format!("{}-wal", default_db.display())).exists());
    assert!(!PathBuf::from(format!("{}-shm", default_db.display())).exists());
    assert_eq!(fs::read_dir(home.join("backups")).unwrap().count(), 2);

    // Human verify output.
    let output = run_with_home(&home, &["backup", "verify", &db_text]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Backup verified: OK"), "{stdout}");
    assert!(stdout.contains("SHA-256"), "{stdout}");
    assert!(stdout.contains("workspaces=1"), "{stdout}");

    // Explicit --output creates missing parent directories and never overwrites.
    let custom_db = temp.path().join("exports").join("snapshot.db");
    let custom_text = custom_db.to_string_lossy().into_owned();
    let (code, value) = json_with_home(&home, &["backup", "create", "--output", &custom_text]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["backup"]["database_path"], custom_text);
    assert!(custom_db.is_file());
    assert!(PathBuf::from(format!("{}.manifest.json", custom_db.display())).is_file());
    assert_eq!(
        fs::read_dir(custom_db.parent().unwrap()).unwrap().count(),
        2
    );

    let before = fs::read(&custom_db).unwrap();
    let (code, value) = json_with_home(&home, &["backup", "create", "--output", &custom_text]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "backup_destination_exists");
    assert!(value["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("never overwritten"));
    assert_eq!(fs::read(&custom_db).unwrap(), before);
    let (code, value) = json_with_home(&home, &["backup", "verify", &custom_text]);
    assert_eq!(code, 0, "{value}");

    // Human create output.
    let output = run_with_home(&home, &["backup", "create"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Backup created and verified."), "{stdout}");
    assert!(stdout.contains("SHA-256"), "{stdout}");
}

#[test]
fn backup_verify_detects_tampering_and_missing_files() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let source_db = temp.path().join("source-backup.db");
    let source_text = source_db.to_string_lossy().into_owned();
    let (code, value) = json_with_home(&home, &["backup", "create", "--output", &source_text]);
    assert_eq!(code, 0, "{value}");
    let source_manifest = PathBuf::from(format!("{}.manifest.json", source_db.display()));

    // Missing database file.
    let missing = temp.path().join("missing.db");
    let missing_text = missing.to_string_lossy().into_owned();
    let (code, value) = json_with_home(&home, &["backup", "verify", &missing_text]);
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "backup_not_found");
    assert!(value["error"]["hint"].as_str().unwrap().contains(".db"));

    // A SQLite file with no manifest is not accepted as a verified backup.
    let no_manifest = temp.path().join("plain.db");
    fs::copy(&source_db, &no_manifest).unwrap();
    let (code, value) =
        json_with_home(&home, &["backup", "verify", &no_manifest.to_string_lossy()]);
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "backup_verification_failed");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("manifest") && message.contains("not found"),
        "{message}"
    );

    // Tamper 1: append one byte to a copy of the database.
    let tampered_db = temp.path().join("tampered.db");
    fs::copy(&source_db, &tampered_db).unwrap();
    fs::copy(
        &source_manifest,
        PathBuf::from(format!("{}.manifest.json", tampered_db.display())),
    )
    .unwrap();
    let mut bytes = fs::read(&tampered_db).unwrap();
    bytes.push(0);
    fs::write(&tampered_db, bytes).unwrap();
    let (code, value) =
        json_with_home(&home, &["backup", "verify", &tampered_db.to_string_lossy()]);
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "backup_verification_failed");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(message.contains("size mismatch"), "{message}");
    assert!(message.contains("sha256 mismatch"), "{message}");

    // Tamper 2: edit only the manifest row counts; the database is untouched.
    let edited_db = temp.path().join("manifest-edited.db");
    fs::copy(&source_db, &edited_db).unwrap();
    let edited_manifest = PathBuf::from(format!("{}.manifest.json", edited_db.display()));
    let mut manifest_json: Value =
        serde_json::from_str(&fs::read_to_string(&source_manifest).unwrap()).unwrap();
    manifest_json["integrity"]["row_counts"]["workspaces"] = serde_json::json!(999);
    fs::write(
        &edited_manifest,
        serde_json::to_string_pretty(&manifest_json).unwrap(),
    )
    .unwrap();
    let (code, value) = json_with_home(&home, &["backup", "verify", &edited_db.to_string_lossy()]);
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "backup_verification_failed");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(message.contains("row counts mismatch"), "{message}");
    assert!(message.contains("workspaces=999"), "{message}");

    // Tamper 3: invalid manifest JSON.
    let bad_manifest_db = temp.path().join("bad-manifest.db");
    fs::copy(&source_db, &bad_manifest_db).unwrap();
    let bad_manifest = PathBuf::from(format!("{}.manifest.json", bad_manifest_db.display()));
    fs::write(&bad_manifest, "{ not json").unwrap();
    let (code, value) = json_with_home(
        &home,
        &["backup", "verify", &bad_manifest_db.to_string_lossy()],
    );
    assert_eq!(code, 1, "{value}");
    assert_eq!(value["error"]["code"], "backup_verification_failed");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("manifest") && message.contains("not valid"),
        "{message}"
    );

    // Tamper 4: unsupported manifest schema version.
    let future_db = temp.path().join("future-manifest.db");
    fs::copy(&source_db, &future_db).unwrap();
    let future_manifest = PathBuf::from(format!("{}.manifest.json", future_db.display()));
    let mut future_json: Value =
        serde_json::from_str(&fs::read_to_string(&source_manifest).unwrap()).unwrap();
    future_json["schema_version"] = serde_json::json!(2);
    fs::write(
        &future_manifest,
        serde_json::to_string(&future_json).unwrap(),
    )
    .unwrap();
    let (code, value) = json_with_home(&home, &["backup", "verify", &future_db.to_string_lossy()]);
    assert_eq!(code, 1, "{value}");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unsupported manifest schema version"));

    // The original backup still verifies and was not modified by failed checks.
    let (code, value) = json_with_home(&home, &["backup", "verify", &source_text]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["backup"]["verified"], true);

    // Human failure output goes to stderr with a hint.
    let output = run_with_home(&home, &["backup", "verify", &tampered_db.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("backup verification failed"), "{stderr}");
    assert!(stderr.contains("hint:"), "{stderr}");
}

#[test]
fn unavailable_commands_are_honest_and_change_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let missing_home = temp.path().join("not-created");
    let snapshot_id = "ws_00000000000000000000000000000000";

    let commands: &[&[&str]] = &[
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

    let output = run_with_home(
        &missing_home,
        &["timeline", "--workspace", snapshot_id, "--limit", "10"],
    );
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

#[test]
fn workspace_excludes_support_dry_run_add_list_and_remove() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let project = make_workspace_dir(temp.path(), "exclude-ws");
    fs::write(project.join("notes.tmp"), "temporary notes").unwrap();
    fs::write(project.join("debug.log"), "log line").unwrap();
    fs::write(project.join(".echoforgeignore"), "*.log\n").unwrap();
    fs::create_dir_all(project.join("node_modules/pkg")).unwrap();
    fs::write(project.join("node_modules/pkg/index.js"), "module").unwrap();
    let args = add_args(&project, "Exclude Alpha", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");

    // Dry-run: scans read-only, shows exclusions with their deciding rule,
    // and persists nothing.
    let (code, value) = json_with_home(
        &home,
        &[
            "workspace",
            "exclude",
            "add",
            "Exclude Alpha",
            "*.tmp",
            "--dry-run",
        ],
    );
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "workspace.exclude.add");
    let exclusion = &value["data"]["exclusion"];
    assert_eq!(exclusion["pattern"], "*.tmp");
    assert_eq!(exclusion["dry_run"], true);
    assert_eq!(exclusion["persisted"], false);
    assert!(exclusion["created_at"].is_null());
    let preview = &exclusion["preview"];
    assert_eq!(preview["scan_complete"], true);
    assert!(preview["scanned_entries"].as_u64().unwrap() >= 2);
    let items = preview["would_exclude"].as_array().unwrap();
    let find_item = |path: &str| -> &Value {
        items
            .iter()
            .find(|item| item["relative_path"] == path)
            .unwrap_or_else(|| panic!("item {path} missing from dry-run: {preview}"))
    };
    let tmp_item = find_item("notes.tmp");
    assert_eq!(tmp_item["entry_type"], "file");
    assert_eq!(tmp_item["excluded_by"]["source"], "workspace");
    assert_eq!(tmp_item["excluded_by"]["pattern"], "*.tmp");
    let log_item = find_item("debug.log");
    assert_eq!(log_item["excluded_by"]["source"], "ignore_file");
    assert_eq!(log_item["excluded_by"]["pattern"], "*.log");
    let modules_item = find_item("node_modules");
    assert_eq!(modules_item["entry_type"], "dir");
    assert_eq!(modules_item["excluded_by"]["source"], "builtin");
    assert_eq!(modules_item["excluded_by"]["pattern"], "node_modules/");
    let ignore_item = find_item(".echoforgeignore");
    assert_eq!(ignore_item["excluded_by"]["source"], "internal");
    assert!(!items
        .iter()
        .any(|item| item["relative_path"] == "src/main.txt"));

    // The dry run did not save the rule or change workspace files.
    let (code, value) = json_with_home(&home, &["workspace", "exclude", "list", "Exclude Alpha"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(
        value["data"]["exclusions"]["workspace_rules"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        fs::read_to_string(project.join(".echoforgeignore")).unwrap(),
        "*.log\n"
    );
    assert!(project.join("notes.tmp").is_file());
    let output = run_with_home(
        &home,
        &[
            "workspace",
            "exclude",
            "add",
            "Exclude Alpha",
            "*.tmp",
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Dry run"), "{stdout}");
    assert!(stdout.contains("No rule was saved"), "{stdout}");

    // Apply and inspect the stored rule.
    let (code, value) = json_with_home(
        &home,
        &["workspace", "exclude", "add", "Exclude Alpha", "*.tmp"],
    );
    assert_eq!(code, 0, "{value}");
    let exclusion = &value["data"]["exclusion"];
    assert_eq!(exclusion["dry_run"], false);
    assert_eq!(exclusion["persisted"], true);
    assert!(exclusion.get("preview").is_none());
    assert!(exclusion["created_at"].as_str().unwrap().ends_with('Z'));

    let (code, value) = json_with_home(&home, &["workspace", "exclude", "list", "Exclude Alpha"]);
    assert_eq!(code, 0, "{value}");
    let exclusions = &value["data"]["exclusions"];
    let rules = exclusions["workspace_rules"].as_array().unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["pattern"], "*.tmp");
    assert_eq!(exclusions["ignore_file"]["exists"], true);
    assert_eq!(
        exclusions["ignore_file"]["rules"],
        serde_json::json!(["*.log"])
    );
    assert_eq!(exclusions["builtin_excludes_enabled"], true);
    assert!(exclusions["builtin_rules"]
        .as_array()
        .unwrap()
        .iter()
        .any(|rule| rule == "node_modules/"));
    assert_eq!(
        exclusions["internal_exclusions"],
        serde_json::json!([".echoforgeignore"])
    );

    // Duplicate and invalid patterns have stable errors and exit codes.
    let (code, value) = json_with_home(
        &home,
        &["workspace", "exclude", "add", "Exclude Alpha", "*.tmp"],
    );
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "duplicate_exclude_rule");
    assert!(value["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("exclude list"));
    for bad in ["!keep", "a\\\\b", "../escape", ""] {
        let (code, value) = json_with_home(
            &home,
            &["workspace", "exclude", "add", "Exclude Alpha", bad],
        );
        assert_eq!(code, 1, "{bad}: {value}");
        assert_eq!(value["error"]["code"], "invalid_exclude_pattern", "{bad}");
        assert!(value["error"]["hint"].is_string());
    }

    let (code, value) = json_with_home(
        &home,
        &["workspace", "exclude", "remove", "Exclude Alpha", "*.tmp"],
    );
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "workspace.exclude.remove");
    assert_eq!(value["data"]["exclusion"]["removed"], true);
    let (code, value) = json_with_home(
        &home,
        &["workspace", "exclude", "remove", "Exclude Alpha", "*.tmp"],
    );
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["error"]["code"], "exclude_rule_not_found");
    let (code, value) = json_with_home(&home, &["workspace", "exclude", "list", "Exclude Alpha"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(
        value["data"]["exclusions"]["workspace_rules"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Nothing in the workspace was modified or deleted.
    assert_eq!(
        fs::read_to_string(project.join("src/main.txt")).unwrap(),
        "fn main() {}\n"
    );
    assert_eq!(
        fs::read_to_string(project.join("notes.tmp")).unwrap(),
        "temporary notes"
    );
    assert_eq!(
        fs::read_to_string(project.join("debug.log")).unwrap(),
        "log line"
    );
    assert_eq!(
        fs::read_to_string(project.join("node_modules/pkg/index.js")).unwrap(),
        "module"
    );
}

#[test]
fn observer_records_events_and_stops_cooperatively() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let project = make_workspace_dir(temp.path(), "observer-ws");
    let args = add_args(&project, "Observer Alpha", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");

    let child = spawn_observer(&home, "Observer Alpha");
    let child_pid = child.id() as u64;
    let status = wait_for_observer(
        &home,
        "observer running",
        Duration::from_secs(15),
        |value| {
            value["data"]["observer"]["state"] == "running"
                && value["data"]["observer"]["lock"]["pid"].as_u64() == Some(child_pid)
                && value["data"]["observer"]["observation"]["checkpoint"]["last_reconcile_complete"]
                    == true
        },
    );
    let observer = &status["data"]["observer"];
    assert_eq!(observer["lock"]["process_alive"], true);
    assert_eq!(observer["session"]["status"], "running");
    assert_eq!(observer["observation"]["workspace_name"], "Observer Alpha");
    assert_eq!(
        observer["observation"]["checkpoint"]["last_reconcile_reason"],
        "startup"
    );
    assert_eq!(
        observer["observation"]["checkpoint"]["last_reconcile_complete"],
        true
    );
    assert!(observer["observation"]["indexed_entries"].as_i64().unwrap() >= 2);

    // A second observer on the same data directory is refused.
    let (code, value) = json_with_home(&home, &["observe", "start", "Observer Alpha"]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "observer_already_running");
    assert!(value["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("observe stop"));

    // Create a file and wait for an event.
    fs::write(project.join("new.txt"), "hello observer").unwrap();
    let status = wait_for_observer(&home, "created event", Duration::from_secs(15), |value| {
        value["data"]["observer"]["observation"]["events"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    });
    let events_after_create = status["data"]["observer"]["observation"]["events"]
        .as_i64()
        .unwrap();
    assert_eq!(
        status["data"]["observer"]["session"]["events_recorded"],
        events_after_create
    );

    // Modify an existing file; metadata is captured by the stored consent scope.
    fs::write(project.join("src/main.txt"), "fn main() { changed }\n").unwrap();
    wait_for_observer(&home, "modified event", Duration::from_secs(15), |value| {
        value["data"]["observer"]["observation"]["events"]
            .as_i64()
            .unwrap_or(0)
            > events_after_create
    });

    let (code, value) = json_with_home(&home, &["observe", "stop"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["command"], "observe.stop");
    let stop = &value["data"]["observer"];
    assert_eq!(stop["stopped"], true);
    assert_eq!(stop["stale_lock_removed"], false);
    assert_eq!(stop["final_status"], "stopped");
    assert!(stop["detail"].as_str().unwrap().contains("cooperatively"));

    let output = wait_child(child, Duration::from_secs(15));
    assert_eq!(output.status.code(), Some(0));
    let final_value = parse_json_output(&output);
    assert_eq!(final_value["ok"], true);
    assert_eq!(final_value["command"], "observe.start");
    let run = &final_value["data"]["observer"];
    assert_eq!(run["status"], "stopped");
    assert_eq!(run["stop_reason"], "stop_requested");
    assert_eq!(run["workspace_name"], "Observer Alpha");
    assert!(run["events_recorded"].as_i64().unwrap() >= 2);
    assert!(run["duplicates_suppressed"].as_i64().unwrap() >= 0);
    assert!(run["reconcile_count"].as_i64().unwrap() >= 1);
    assert!(run["stopped_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(run["checkpoint"]["last_reconcile_complete"], true);

    assert!(!home.join(".echoforge-observer.lock").exists());
    assert!(!home.join(".echoforge-observer.stop").exists());
    let (code, value) = json_with_home(&home, &["observe", "status"]);
    assert_eq!(code, 0, "{value}");
    let observer = &value["data"]["observer"];
    assert_eq!(observer["state"], "not_running");
    assert_eq!(observer["session"]["status"], "stopped");
    assert_eq!(observer["session"]["stop_reason"], "stop_requested");
    assert!(observer["observation"]["events"].as_i64().unwrap() >= 2);
    assert!(observer["observation"]["indexed_entries"].as_i64().unwrap() >= 3);
    assert_eq!(observer["observation"]["open_gaps"], 0);

    // Stopping again is an honest no-op.
    let (code, value) = json_with_home(&home, &["observe", "stop"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["observer"]["stopped"], false);
    assert!(value["data"]["observer"]["detail"]
        .as_str()
        .unwrap()
        .contains("no observer is running"));

    // The observer only read the workspace: our own writes are intact.
    assert_eq!(
        fs::read_to_string(project.join("new.txt")).unwrap(),
        "hello observer"
    );
    assert_eq!(
        fs::read_to_string(project.join("src/main.txt")).unwrap(),
        "fn main() { changed }\n"
    );
}

#[test]
fn observer_stops_on_pause_and_stale_lock_is_reported_and_cleared() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("store");
    init_store(&home);
    let project = make_workspace_dir(temp.path(), "pause-ws");
    let args = add_args(&project, "Pause Alpha", &["--consent"]);
    let (code, value) = json_with_home(&home, &refs(&args));
    assert_eq!(code, 0, "{value}");
    let workspace_id = value["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // First session establishes the checkpoint and stops cleanly.
    let child = spawn_observer(&home, "Pause Alpha");
    wait_for_observer(&home, "first run", Duration::from_secs(15), |value| {
        value["data"]["observer"]["state"] == "running"
    });
    let (code, _) = json_with_home(&home, &["observe", "stop"]);
    assert_eq!(code, 0);
    let output = wait_child(child, Duration::from_secs(15));
    assert_eq!(output.status.code(), Some(0));

    // Second session records and recovers an observer_restart gap at startup.
    let child = spawn_observer(&home, "Pause Alpha");
    let status = wait_for_observer(
        &home,
        "restart gap recovered",
        Duration::from_secs(15),
        |value| {
            value["data"]["observer"]["state"] == "running"
                && value["data"]["observer"]["observation"]["latest_gap"]["reason"]
                    == "observer_restart"
                && value["data"]["observer"]["observation"]["latest_gap"]
                    ["recovered_by_reconciliation"]
                    == true
        },
    );
    assert!(
        !status["data"]["observer"]["observation"]["latest_gap"]["started_at"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    assert!(
        status["data"]["observer"]["observation"]["gaps"]
            .as_i64()
            .unwrap()
            >= 1
    );

    // Pausing the workspace stops the running observer.
    let (code, value) = json_with_home(&home, &["workspace", "pause", "Pause Alpha"]);
    assert_eq!(code, 0, "{value}");
    let output = wait_child(child, Duration::from_secs(15));
    assert_eq!(output.status.code(), Some(0));
    let final_value = parse_json_output(&output);
    let run = &final_value["data"]["observer"];
    assert_eq!(run["status"], "stopped");
    assert_eq!(run["stop_reason"], "workspace_paused");
    assert!(!home.join(".echoforge-observer.lock").exists());
    let (code, value) = json_with_home(&home, &["observe", "status"]);
    assert_eq!(code, 0, "{value}");
    let observer = &value["data"]["observer"];
    assert_eq!(observer["state"], "not_running");
    assert_eq!(observer["session"]["stop_reason"], "workspace_paused");

    // Observation is refused while the workspace is paused.
    let (code, value) = json_with_home(&home, &["observe", "start", "Pause Alpha"]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "workspace_paused");
    assert!(value["error"]["hint"].as_str().unwrap().contains("resume"));
    let (code, _) = json_with_home(&home, &["workspace", "resume", "Pause Alpha"]);
    assert_eq!(code, 0);

    // A lock naming a dead process is reported as stale, not silently erased.
    let stale_lock = home.join(".echoforge-observer.lock");
    fs::write(
        &stale_lock,
        format!(
            r#"{{"session_id":"obs_stale_test","workspace_id":"{workspace_id}","pid":4294967294,"started_at":"2026-12-18T00:00:00Z"}}"#
        ),
    )
    .unwrap();
    let (code, value) = json_with_home(&home, &["observe", "status"]);
    assert_eq!(code, 0, "{value}");
    let observer = &value["data"]["observer"];
    assert_eq!(observer["state"], "stale_lock");
    assert_eq!(observer["lock"]["process_alive"], false);
    assert!(observer["detail"]
        .as_str()
        .unwrap()
        .contains("observe stop"));

    let (code, value) = json_with_home(&home, &["health"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["status"], "warning");
    assert_eq!(value["data"]["observer"]["status"], "stale_lock");
    let observer_check = value["data"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == "observer")
        .unwrap()
        .clone();
    assert_eq!(observer_check["status"], "warning");
    assert!(observer_check["remediation"].is_string());

    let (code, value) = json_with_home(&home, &["doctor"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["status"], "warning");
    let observer_check = value["data"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == "observer")
        .unwrap()
        .clone();
    assert_eq!(observer_check["status"], "warning");
    assert!(observer_check["remediation"].is_string());

    // Starting refuses a stale lock and points to `observe stop`.
    let (code, value) = json_with_home(&home, &["observe", "start", "Pause Alpha"]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "stale_observer_lock");
    assert!(value["error"]["hint"]
        .as_str()
        .unwrap()
        .contains("observe stop"));
    assert!(stale_lock.exists());

    // `observe stop` clears the stale lock explicitly; no process was running.
    let (code, value) = json_with_home(&home, &["observe", "stop"]);
    assert_eq!(code, 0, "{value}");
    let stop = &value["data"]["observer"];
    assert_eq!(stop["stopped"], false);
    assert_eq!(stop["stale_lock_removed"], true);
    assert!(stop["detail"].as_str().unwrap().contains("stale"));
    assert!(!stale_lock.exists());
    let (code, value) = json_with_home(&home, &["observe", "status"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["observer"]["state"], "not_running");
    let (code, value) = json_with_home(&home, &["health"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["status"], "ok");
    assert_eq!(value["data"]["observer"]["status"], "not_running");
}
