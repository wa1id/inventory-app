//! `thuis-print-agent`: setup, run, test. See the library docs.

// The CLI talks to the person at the terminal.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use thuis_print_agent::config::{CONFIG_FILE, TOKEN_FILE, config_dir};
use thuis_print_agent::{AgentError, Config, Token};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "thuis-print-agent",
    version,
    about = "Prints the household's labels: takes print jobs from the Thuis server and sends them to the label printer."
)]
struct Cli {
    /// The config file [default: ~/.config/thuis/print-agent.toml].
    #[arg(long, global = true, env = "THUIS_PRINT_AGENT_CONFIG")]
    config: Option<PathBuf>,
    /// The token file [default: print-agent.token next to the config].
    #[arg(long, global = true, env = "THUIS_PRINT_AGENT_TOKEN_FILE")]
    token_file: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Ask for the server, the printer and the token, and save them.
    Setup,
    /// Print the household's labels until stopped.
    Run,
    /// Print a test label made on this computer (no server needed).
    Test {
        /// Show the label's printer commands instead of printing.
        #[arg(long)]
        dry_run: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("thuis-print-agent: cannot start: {err}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(start(cli)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("thuis-print-agent: {err}");
            ExitCode::from(err.exit_code())
        }
    }
}

async fn start(cli: Cli) -> Result<(), AgentError> {
    let config_path = match cli.config {
        Some(path) => path,
        None => config_dir()?.join(CONFIG_FILE),
    };
    let token_path = match cli.token_file {
        Some(path) => path,
        None => config_path
            .parent()
            .map_or_else(|| PathBuf::from(TOKEN_FILE), |dir| dir.join(TOKEN_FILE)),
    };
    match cli.command {
        Command::Setup => {
            let stdin = std::io::stdin();
            let hide = stdin.is_terminal();
            thuis_print_agent::setup::setup(
                &mut stdin.lock(),
                &mut std::io::stdout(),
                &config_path,
                &token_path,
                hide,
            )
        }
        Command::Test { dry_run } => {
            let config = Config::load(&config_path)?;
            let label = thuis_print_agent::print_test_label(&config, dry_run).await?;
            if dry_run {
                print!("{label}");
            } else {
                println!("Sent a test label to {}.", config.queue);
            }
            Ok(())
        }
        Command::Run => {
            logging();
            let config = Config::load(&config_path)?;
            let token = Token::load(&token_path)?;
            let shutdown = CancellationToken::new();
            tokio::spawn(stop_on_signal(shutdown.clone()));
            thuis_print_agent::run(config, token, shutdown).await
        }
    }
}

/// Logs to stderr (journald under systemd, which adds its own timestamps).
/// `THUIS_PRINT_AGENT_LOG` sets the filter (default `info`).
fn logging() {
    let filter =
        EnvFilter::try_from_env("THUIS_PRINT_AGENT_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false);
    if std::env::var_os("JOURNAL_STREAM").is_some() {
        builder.without_time().with_ansi(false).init();
    } else {
        builder.init();
    }
}

async fn stop_on_signal(shutdown: CancellationToken) {
    let mut term = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(term) => term,
        Err(err) => {
            tracing::warn!(error = %err, "cannot watch for SIGTERM");
            let _ = tokio::signal::ctrl_c().await;
            shutdown.cancel();
            return;
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    tracing::info!("stopping");
    shutdown.cancel();
}
