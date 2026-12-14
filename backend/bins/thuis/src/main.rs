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

// A command-line tool prints its results.
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod admin;
mod error;
mod healthcheck;
mod migrate;
mod registry;
mod serve;
mod telemetry;
mod verify;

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
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Serve => serve::run().await.map(|()| ExitCode::SUCCESS),
        Command::Migrate { status } => migrate::run(status).await.map(|()| ExitCode::SUCCESS),
        Command::Verify => verify::run().await,
        Command::Admin { command } => admin::run(command).await.map(|()| ExitCode::SUCCESS),
        Command::Openapi => print_openapi().map(|()| ExitCode::SUCCESS),
        Command::Healthcheck { live } => healthcheck::run(live).await,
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
