use thuis_kernel::config::{ConfigError, LogConfig, LogFormat};
use tracing_subscriber::EnvFilter;

use crate::error::CliError;

/// Logs to stderr (stdout stays clean for command output), as JSON lines in
/// production or human-readable in development. An invalid `THUIS_LOG` is a
/// configuration error, like every other bad variable.
pub fn init(log: &LogConfig) -> Result<(), CliError> {
    let filter = filter(&log.filter)?;
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    let result = match log.format {
        LogFormat::Json => builder
            .json()
            .with_current_span(true)
            .with_span_list(false)
            .try_init(),
        LogFormat::Pretty => builder.try_init(),
    };
    if let Err(err) = result {
        eprintln!("logging was already initialised: {err}");
    }
    Ok(())
}

fn filter(directives: &str) -> Result<EnvFilter, ConfigError> {
    EnvFilter::try_new(directives).map_err(|err| ConfigError::Invalid {
        var: "THUIS_LOG",
        reason: format!("{directives:?} is not a tracing filter: {err}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_thuis_log_is_a_configuration_error() {
        assert!(filter("info,sqlx::postgres::notice=warn").is_ok());
        assert!(filter("info,thuis_api=debug").is_ok());
        let err = filter("not=a=filter").unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::Invalid {
                    var: "THUIS_LOG",
                    ..
                }
            ),
            "{err}"
        );
    }
}
