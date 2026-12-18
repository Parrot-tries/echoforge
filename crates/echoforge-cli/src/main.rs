//! ECHOFORGE command-line entry point.
//!
//! Exit codes: 0 success, 1 failure, 2 usage error (argument parser), 3
//! workspace reference not found or ambiguous, 4 conflict or invalid state,
//! 5 explicit consent or confirmation required, 6 command not available in
//! this build. JSON output uses the versioned envelope `schema_version: 1`.

mod cli;
mod render;

use clap::Parser;
use cli::{
    BackupCommand, Cli, Command, ConfigCommand, ExcludeCommand, ObserveCommand, WorkspaceCommand,
};
use echoforge_app::backup::{create_backup, verify_backup};
use echoforge_app::config_view::effective_config;
use echoforge_app::diagnostics::{run_doctor, run_health};
use echoforge_app::error::AppError;
use echoforge_app::exclude_ops::{add_exclude, list_excludes, remove_exclude};
use echoforge_app::init::initialize;
use echoforge_app::observer_ops::{observer_status, run_observer, stop_observer};
use echoforge_app::paths::path_text;
use echoforge_app::workspace_ops::{
    add_workspace, forget_workspace, get_workspace, list_workspaces, set_paused,
};
use echoforge_app::App;
use serde::Serialize;
use serde_json::json;
use std::path::Path;
use std::process::ExitCode;

const JSON_SCHEMA_VERSION: u32 = 1;

/// Rendered output and process exit code for one command.
struct Output {
    text: String,
    exit_code: i32,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    init_tracing();
    tracing::debug!("echoforge command starting");
    match execute(cli).await {
        Ok(output) => {
            print!("{}", output.text);
            ExitCode::from(output.exit_code as u8)
        }
        Err(err) => {
            print_error(&err, json);
            ExitCode::from(err.exit_code() as u8)
        }
    }
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("ECHOFORGE_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .try_init();
}

async fn execute(cli: Cli) -> Result<Output, AppError> {
    let json = cli.json;
    let data_dir = cli.data_dir.as_deref();
    match cli.command {
        Command::Init => {
            let outcome = initialize(data_dir).await?;
            if json {
                json_output("init", &outcome, 0)
            } else {
                Ok(human(render::init(&outcome)))
            }
        }
        Command::Config {
            command: ConfigCommand::Show,
        } => {
            let app = App::open(data_dir).await?;
            let entries = effective_config(&app);
            let result = if json {
                json_output(
                    "config.show",
                    &json!({
                        "data_dir": path_text(&app.data_dir.path),
                        "data_dir_source": app.data_dir.source.label(),
                        "config_file": path_text(&app.config_file),
                        "entries": entries,
                    }),
                    0,
                )
            } else {
                Ok(human(render::config_show(
                    &entries,
                    &app.config_file,
                    &app.data_dir.path,
                )))
            };
            app.close().await;
            result
        }
        Command::Workspace { command } => execute_workspace(command, data_dir, json).await,
        Command::Health => {
            let app = App::open(data_dir).await?;
            let result = run_health(&app).await;
            app.close().await;
            let report = result?;
            let exit_code = if report.status == "failure" { 1 } else { 0 };
            if json {
                json_output("health", &report, exit_code)
            } else {
                Ok(Output {
                    text: render::health(&report),
                    exit_code,
                })
            }
        }
        Command::Doctor => {
            let report = run_doctor(data_dir).await?;
            let exit_code = if report.status == "failure" { 1 } else { 0 };
            if json {
                json_output("doctor", &report, exit_code)
            } else {
                Ok(Output {
                    text: render::doctor(&report),
                    exit_code,
                })
            }
        }
        Command::Observe { command } => execute_observe(command, data_dir, json).await,
        Command::Timeline(_) => Err(AppError::Unavailable {
            command: "timeline",
            milestone: "M3",
        }),
        Command::Snapshot { command } => Err(AppError::Unavailable {
            command: command.name(),
            milestone: "M4-M5",
        }),
        Command::Drift { command } => Err(AppError::Unavailable {
            command: command.name(),
            milestone: "M6-M7",
        }),
        Command::Graph { command } => Err(AppError::Unavailable {
            command: command.name(),
            milestone: "M8",
        }),
        Command::Search(_) => Err(AppError::Unavailable {
            command: "search",
            milestone: "M9",
        }),
        Command::Backup { command } => execute_backup(command, data_dir, json).await,
        Command::Tui => Err(AppError::Unavailable {
            command: "tui",
            milestone: "M10",
        }),
    }
}

async fn execute_workspace(
    command: WorkspaceCommand,
    data_dir: Option<&Path>,
    json: bool,
) -> Result<Output, AppError> {
    match command {
        WorkspaceCommand::Add(args) => {
            let app = App::open(data_dir).await?;
            let result = add_workspace(
                &app,
                &args.path,
                &args.name,
                args.consent,
                args.content_hash,
            )
            .await;
            app.close().await;
            let workspace = result?;
            if json {
                json_output("workspace.add", &json!({ "workspace": workspace }), 0)
            } else {
                Ok(human(render::workspace_add(&workspace)))
            }
        }
        WorkspaceCommand::List => {
            let app = App::open(data_dir).await?;
            let result = list_workspaces(&app).await;
            app.close().await;
            let workspaces = result?;
            if json {
                json_output("workspace.list", &json!({ "workspaces": workspaces }), 0)
            } else {
                Ok(human(render::workspace_list(&workspaces)))
            }
        }
        WorkspaceCommand::Show { workspace } => {
            let app = App::open(data_dir).await?;
            let result = get_workspace(&app, &workspace).await;
            app.close().await;
            let workspace = result?;
            if json {
                json_output("workspace.show", &json!({ "workspace": workspace }), 0)
            } else {
                Ok(human(render::workspace_show(&workspace)))
            }
        }
        WorkspaceCommand::Pause { workspace } => {
            set_paused_output(data_dir, json, &workspace, true).await
        }
        WorkspaceCommand::Resume { workspace } => {
            set_paused_output(data_dir, json, &workspace, false).await
        }
        WorkspaceCommand::Forget { workspace, confirm } => {
            let app = App::open(data_dir).await?;
            let result = forget_workspace(&app, &workspace, confirm).await;
            app.close().await;
            let outcome = result?;
            if json {
                json_output(
                    "workspace.forget",
                    &json!({
                        "forgotten": outcome.workspace,
                        "exclusions_removed": outcome.exclusions_removed,
                    }),
                    0,
                )
            } else {
                Ok(human(render::workspace_forgotten(&outcome)))
            }
        }
        WorkspaceCommand::Exclude { command } => execute_exclude(command, data_dir, json).await,
    }
}

async fn execute_exclude(
    command: ExcludeCommand,
    data_dir: Option<&Path>,
    json: bool,
) -> Result<Output, AppError> {
    match command {
        ExcludeCommand::List { workspace } => {
            let app = App::open(data_dir).await?;
            let result = list_excludes(&app, &workspace).await;
            app.close().await;
            let outcome = result?;
            if json {
                json_output(
                    "workspace.exclude.list",
                    &json!({ "exclusions": outcome }),
                    0,
                )
            } else {
                Ok(human(render::exclude_list(&outcome)))
            }
        }
        ExcludeCommand::Add {
            workspace,
            pattern,
            dry_run,
        } => {
            let app = App::open(data_dir).await?;
            let result = add_exclude(&app, &workspace, &pattern, dry_run).await;
            app.close().await;
            let outcome = result?;
            if json {
                json_output("workspace.exclude.add", &json!({ "exclusion": outcome }), 0)
            } else {
                Ok(human(render::exclude_add(&outcome)))
            }
        }
        ExcludeCommand::Remove { workspace, pattern } => {
            let app = App::open(data_dir).await?;
            let result = remove_exclude(&app, &workspace, &pattern).await;
            app.close().await;
            let outcome = result?;
            if json {
                json_output(
                    "workspace.exclude.remove",
                    &json!({ "exclusion": outcome }),
                    0,
                )
            } else {
                Ok(human(render::exclude_remove(&outcome)))
            }
        }
    }
}

async fn execute_observe(
    command: ObserveCommand,
    data_dir: Option<&Path>,
    json: bool,
) -> Result<Output, AppError> {
    match command {
        ObserveCommand::Start { workspace } => {
            let app = App::open(data_dir).await?;
            let result = run_observer(&app, &workspace).await;
            app.close().await;
            let outcome = result?;
            if json {
                json_output("observe.start", &json!({ "observer": outcome }), 0)
            } else {
                Ok(human(render::observe_start(&outcome)))
            }
        }
        ObserveCommand::Status => {
            let app = App::open(data_dir).await?;
            let result = observer_status(&app).await;
            app.close().await;
            let outcome = result?;
            if json {
                json_output("observe.status", &json!({ "observer": outcome }), 0)
            } else {
                Ok(human(render::observe_status(&outcome)))
            }
        }
        ObserveCommand::Stop => {
            let app = App::open(data_dir).await?;
            let result = stop_observer(&app).await;
            app.close().await;
            let outcome = result?;
            if json {
                json_output("observe.stop", &json!({ "observer": outcome }), 0)
            } else {
                Ok(human(render::observe_stop(&outcome)))
            }
        }
    }
}

async fn execute_backup(
    command: BackupCommand,
    data_dir: Option<&Path>,
    json: bool,
) -> Result<Output, AppError> {
    match command {
        BackupCommand::Create(args) => {
            let app = App::open(data_dir).await?;
            let result = create_backup(&app, args.output.as_deref()).await;
            app.close().await;
            let outcome = result?;
            if json {
                json_output("backup.create", &json!({ "backup": outcome }), 0)
            } else {
                Ok(human(render::backup_create(&outcome)))
            }
        }
        BackupCommand::Verify { path } => {
            let outcome = verify_backup(&path).await?;
            if json {
                json_output("backup.verify", &json!({ "backup": outcome }), 0)
            } else {
                Ok(human(render::backup_verify(&outcome)))
            }
        }
    }
}

async fn set_paused_output(
    data_dir: Option<&Path>,
    json: bool,
    reference: &str,
    pause: bool,
) -> Result<Output, AppError> {
    let app = App::open(data_dir).await?;
    let result = set_paused(&app, reference, pause).await;
    app.close().await;
    let workspace = result?;
    if json {
        let command = if pause {
            "workspace.pause"
        } else {
            "workspace.resume"
        };
        json_output(command, &json!({ "workspace": workspace }), 0)
    } else {
        let action = if pause { "paused" } else { "resumed" };
        Ok(human(render::workspace_status(&workspace, action)))
    }
}

fn human(mut text: String) -> Output {
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Output { text, exit_code: 0 }
}

fn json_output<T: Serialize>(command: &str, data: &T, exit_code: i32) -> Result<Output, AppError> {
    let envelope = json!({
        "schema_version": JSON_SCHEMA_VERSION,
        "ok": true,
        "command": command,
        "data": data,
    });
    let mut text = serde_json::to_string_pretty(&envelope).map_err(|err| AppError::Internal {
        message: format!("could not serialize JSON output: {err}"),
    })?;
    text.push('\n');
    Ok(Output { text, exit_code })
}

fn print_error(err: &AppError, json: bool) {
    if json {
        let envelope = json!({
            "schema_version": JSON_SCHEMA_VERSION,
            "ok": false,
            "error": {
                "code": err.code(),
                "message": err.to_string(),
                "hint": err.hint(),
            },
        });
        match serde_json::to_string_pretty(&envelope) {
            Ok(text) => println!("{text}"),
            Err(_) => eprintln!("error: {err}"),
        }
    } else {
        eprintln!("error: {err}");
        if let Some(hint) = err.hint() {
            eprintln!("hint: {hint}");
        }
    }
}
