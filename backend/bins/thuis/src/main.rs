//! `thuis`: the server binary.
//!
//! ```text
//! thuis serve                                  run the API (migrates first if THUIS_MIGRATION_DATABASE_URL is set)
//! thuis migrate [--status]                     apply (or list) migrations as thuis_owner
//! thuis verify                                 migrations, API role, row counts (restore tests)
//! thuis admin create-user --name N [--admin]   create a person with a personal space
//! thuis admin invite --user ID | --name N      a one-time invite link + QR code (15 minutes)
//! thuis admin login-link [--user ID]           a one-time console sign-in link (15 minutes)
//! thuis admin agent-token --name N --scope S   a print-agent / thuis-backup credential
//! thuis openapi                                print the OpenAPI document
//! thuis healthcheck [--live]                   probe this server's /readyz (or /healthz); the image's HEALTHCHECK
//! ```
//!
//! Hidden: `thuis render-worker --library <path> --memory-limit-bytes <n>`,
//! the label renderer's sandboxed child process (`thuis_render::worker`),
//! started by the server itself, one per PDF operation.

// A command-line tool prints its results.
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod admin;
mod error;
mod healthcheck;
mod migrate;
mod registry;
mod render_check;
mod serve;
mod telemetry;
mod verify;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::error::CliError;

#[derive(Debug, Parser)]
#[command(name = "thuis", version, about = "Thuis: the household home platform")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the API server. Applies pending migrations first when
    /// THUIS_MIGRATION_DATABASE_URL is set.
    Serve,
    /// Apply pending migrations (kernel, then each module) as thuis_owner.
    Migrate {
        /// Only show which migrations are applied and pending.
        #[arg(long)]
        status: bool,
    },
    /// Check a database: every migration applied, the API role
    /// (THUIS_DATABASE_URL) bound by row-level security, and row counts per
    /// table. Exits non-zero when migrations are missing or failed, or the
    /// API role could bypass row-level security.
    Verify,
    /// Household administration.
    Admin {
        #[command(subcommand)]
        command: admin::AdminCommand,
    },
    /// Print the OpenAPI 3.1 document (input for the Swift client generator).
    Openapi,
    /// Probe the server on THUIS_BIND (loopback): exit 0 when GET /readyz
    /// answers 200. The container image's HEALTHCHECK (it has no shell or
    /// curl).
    Healthcheck {
        /// Probe /healthz (the process is up) instead of /readyz.
        #[arg(long)]
        live: bool,
    },
    /// The label renderer's worker: renders one PDF request from stdin
    /// under a memory limit and a sandbox. Started by the server.
    #[command(hide = true)]
    RenderWorker {
        /// Absolute path of libpdfium.so.
        #[arg(long)]
        library: PathBuf,
        /// The address-space limit the worker sets on itself first.
        #[arg(long)]
        memory_limit_bytes: u64,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // The render worker runs before any runtime, thread or logging starts:
    // it limits its own address space, so it must stay a lean,
    // single-threaded process.
    if let Command::RenderWorker {
        library,
        memory_limit_bytes,
    } = cli.command
    {
        return thuis_render::worker::run(&thuis_render::WorkerArgs {
            library_path: library,
            memory_limit_bytes,
        });
    }
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(run(cli)),
        Err(err) => {
            eprintln!("error: the async runtime did not start: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> ExitCode {
    let result = match cli.command {
        Command::Serve => serve::run().await.map(|()| ExitCode::SUCCESS),
        Command::Migrate { status } => migrate::run(status).await.map(|()| ExitCode::SUCCESS),
        Command::Verify => verify::run().await,
        Command::Admin { command } => admin::run(command).await.map(|()| ExitCode::SUCCESS),
        Command::Openapi => print_openapi().map(|()| ExitCode::SUCCESS),
        Command::Healthcheck { live } => healthcheck::run(live).await,
        // Handled in main, before the runtime starts.
        Command::RenderWorker { .. } => Ok(ExitCode::FAILURE),
    };
    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            let mut source = std::error::Error::source(&err);
            while let Some(cause) = source {
                eprintln!("  caused by: {cause}");
                source = cause.source();
            }
            ExitCode::FAILURE
        }
    }
}

fn print_openapi() -> Result<(), CliError> {
    let modules = registry::modules()?;
    let document = thuis_api::openapi_document(&modules);
    let duplicates = thuis_api::openapi::duplicate_operation_ids(&document);
    if !duplicates.is_empty() {
        return Err(CliError::OpenApi(format!(
            "operation ids must be unique: {}",
            duplicates.join("; ")
        )));
    }
    let unresolved = thuis_api::openapi::unresolved_references(&document);
    if !unresolved.is_empty() {
        return Err(CliError::OpenApi(format!(
            "references to nothing in the document: {}",
            unresolved.join(", ")
        )));
    }
    let audiences = thuis_api::openapi::unknown_audiences(&document);
    if !audiences.is_empty() {
        return Err(CliError::OpenApi(format!(
            "unknown audiences (use {}): {}",
            thuis_api::openapi::audience::ALL.join(", "),
            audiences.join("; ")
        )));
    }
    println!("{}", serde_json::to_string_pretty(&document)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::{Cli, Command, admin::AdminCommand};

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn the_production_openapi_document_has_unique_operation_ids() {
        let modules = crate::registry::modules().unwrap();
        let document = thuis_api::openapi_document(&modules);
        assert_eq!(
            thuis_api::openapi::duplicate_operation_ids(&document),
            Vec::<String>::new()
        );
    }

    /// Every `$ref` points at something in the document (the iPhone
    /// client's generator stops on one that does not).
    #[test]
    fn every_reference_in_the_production_openapi_document_resolves() {
        let modules = crate::registry::modules().unwrap();
        let document = thuis_api::openapi_document(&modules);
        assert_eq!(
            thuis_api::openapi::unresolved_references(&document),
            Vec::<String>::new()
        );
        // The two query-only enums of GET /returns/cases are published.
        let schemas = &document.components.as_ref().unwrap().schemas;
        for name in ["ReturnsCaseFilter", "ReturnsCaseSort", "SpaceScope"] {
            assert!(schemas.contains_key(name), "{name} is not published");
        }
    }

    /// The operations the apps never call carry `x-thuis-audience`, with
    /// the same operation ids as before; every other operation has none.
    #[test]
    fn operations_the_apps_never_call_say_who_they_are_for() {
        let modules = crate::registry::modules().unwrap();
        let document = thuis_api::openapi_document(&modules);
        assert_eq!(
            thuis_api::openapi::unknown_audiences(&document),
            Vec::<String>::new()
        );
        let expected: std::collections::BTreeMap<String, String> = [
            ("events_jobs_cancel", "console"),
            ("events_jobs_get", "console"),
            ("events_jobs_list", "console"),
            ("events_jobs_retry", "console"),
            ("identity_auth_callback", "browser"),
            ("identity_auth_csrf", "console"),
            ("identity_auth_login", "browser"),
            ("identity_auth_logout_form", "console"),
            ("identity_invite_confirm", "browser"),
            ("identity_invite_open", "browser"),
            ("identity_login_link_show", "browser"),
            ("identity_login_link_use", "browser"),
            ("platform_audit_list", "console"),
            ("platform_system_backup_report", "agent"),
            ("printing_agent_heartbeat", "agent"),
            ("printing_agent_jobs_claim", "agent"),
            ("printing_agent_jobs_result", "agent"),
            ("printing_agent_stream", "agent"),
            ("system_health_get", "probe"),
            ("system_readiness_get", "probe"),
        ]
        .into_iter()
        .map(|(id, audience)| (id.to_owned(), audience.to_owned()))
        .collect();
        assert_eq!(thuis_api::openapi::audiences(&document), expected);

        // Every route an agent credential uses is marked `agent`, so a new
        // one cannot slip into the app's client unmarked.
        let json = serde_json::to_value(&document).unwrap();
        for (path, item) in json["paths"].as_object().unwrap() {
            let agent_path = path.starts_with("/api/v1/printing/agent/")
                || path == "/api/v1/system/backup-reports";
            for (method, operation) in item.as_object().unwrap() {
                let audience = operation.get("x-thuis-audience");
                if agent_path {
                    assert_eq!(
                        audience,
                        Some(&serde_json::json!("agent")),
                        "{method} {path}"
                    );
                }
            }
        }
    }

    #[test]
    fn parses_the_app_session_command() {
        let id = "0192f0c1-0000-7000-8000-000000000001";
        let cli = Cli::parse_from([
            "thuis",
            "admin",
            "app-session",
            "--user",
            id,
            "--device-name",
            "Dev iPhone",
        ]);
        let Command::Admin {
            command: AdminCommand::AppSession { user, device_name },
        } = cli.command
        else {
            panic!("wrong command");
        };
        assert_eq!(user.to_string(), id);
        assert_eq!(device_name.as_deref(), Some("Dev iPhone"));
        let cli = Cli::parse_from(["thuis", "admin", "app-session", "--user", id]);
        assert!(matches!(
            cli.command,
            Command::Admin {
                command: AdminCommand::AppSession {
                    device_name: None,
                    ..
                }
            }
        ));
        // --user is required.
        assert!(Cli::try_parse_from(["thuis", "admin", "app-session"]).is_err());
    }

    #[test]
    fn parses_identity_commands() {
        let cli = Cli::parse_from(["thuis", "admin", "login-link"]);
        assert!(matches!(
            cli.command,
            Command::Admin {
                command: AdminCommand::LoginLink { user: None }
            }
        ));
        let id = "0192f0c1-0000-7000-8000-000000000001";
        let cli = Cli::parse_from(["thuis", "admin", "invite", "--user", id]);
        let Command::Admin {
            command: AdminCommand::Invite { user, name, .. },
        } = cli.command
        else {
            panic!("wrong command");
        };
        assert_eq!(user.map(|u| u.to_string()).as_deref(), Some(id));
        assert_eq!(name, None);
        let cli = Cli::parse_from([
            "thuis",
            "admin",
            "invite",
            "--name",
            "Sam",
            "--space",
            &format!("{id}:editor"),
        ]);
        let Command::Admin {
            command: AdminCommand::Invite { spaces, .. },
        } = cli.command
        else {
            panic!("wrong command");
        };
        assert_eq!(spaces.len(), 1);
        // Either an existing person or someone new, not both, not neither.
        assert!(Cli::try_parse_from(["thuis", "admin", "invite"]).is_err());
        assert!(
            Cli::try_parse_from(["thuis", "admin", "invite", "--user", id, "--name", "X"]).is_err()
        );
        let cli = Cli::parse_from([
            "thuis",
            "admin",
            "agent-token",
            "--name",
            "Print agent",
            "--scope",
            "printing.agent",
        ]);
        let Command::Admin {
            command: AdminCommand::AgentToken { name, scopes, user },
        } = cli.command
        else {
            panic!("wrong command");
        };
        assert_eq!(
            (name.as_str(), scopes, user),
            ("Print agent", vec!["printing.agent".to_owned()], None)
        );
        assert!(Cli::try_parse_from(["thuis", "admin", "agent-token", "--name", "x"]).is_err());
    }

    #[test]
    fn parses_the_hidden_render_worker() {
        // The renderer starts `thuis <SUBCOMMAND> --library .. --memory-limit-bytes ..`.
        let cli = Cli::parse_from([
            "thuis",
            thuis_render::WorkerCommand::SUBCOMMAND,
            "--library",
            "/usr/local/lib/libpdfium.so",
            "--memory-limit-bytes",
            "536870912",
        ]);
        let Command::RenderWorker {
            library,
            memory_limit_bytes,
        } = cli.command
        else {
            panic!("wrong command");
        };
        assert_eq!(
            library,
            std::path::PathBuf::from("/usr/local/lib/libpdfium.so")
        );
        assert_eq!(memory_limit_bytes, 536_870_912);
        // Not in the help.
        let help = Cli::command().render_help().to_string();
        assert!(!help.contains("render-worker"), "{help}");
    }

    #[test]
    fn parses_healthcheck() {
        let cli = Cli::parse_from(["thuis", "healthcheck"]);
        assert!(matches!(cli.command, Command::Healthcheck { live: false }));
        let cli = Cli::parse_from(["thuis", "healthcheck", "--live"]);
        assert!(matches!(cli.command, Command::Healthcheck { live: true }));
    }

    #[test]
    fn parses_create_user() {
        let cli = Cli::parse_from([
            "thuis",
            "admin",
            "create-user",
            "--name",
            "Walid",
            "--admin",
        ]);
        let Command::Admin {
            command:
                AdminCommand::CreateUser {
                    name,
                    admin,
                    locale,
                },
        } = cli.command
        else {
            panic!("wrong command");
        };
        assert_eq!(
            (name.as_str(), admin, locale.as_str()),
            ("Walid", true, "nl")
        );
    }
}
