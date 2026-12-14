//! `thuis-print-agent setup`: asks for the server, the printer and the
//! token, and writes the config and token files (mode 0600).

use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::AgentError;
use crate::config::{
    Config, DEFAULT_PRINTER_NAME, DEFAULT_QUEUE, Token, check_printer_name, check_queue, server_url,
};

/// Asks the questions on `output`, reads answers from `input`, writes
/// `config_path` and `token_path`. Keeps the answers of an existing config
/// as defaults. With `hide_token`, the terminal does not echo the token.
pub fn setup(
    input: &mut impl BufRead,
    output: &mut impl Write,
    config_path: &Path,
    token_path: &Path,
    hide_token: bool,
) -> Result<(), AgentError> {
    let existing = Config::load(config_path).ok();
    let say = |output: &mut dyn Write, text: &str| -> Result<(), AgentError> {
        output
            .write_all(text.as_bytes())
            .and_then(|()| output.flush())
            .map_err(|e| AgentError::Config(format!("cannot write to the terminal: {e}")))
    };
    say(
        output,
        "Set up the Thuis print agent. Press Enter to keep the value in [brackets].\n\n",
    )?;

    let server = ask(
        input,
        output,
        "Thuis server address (https://...)",
        existing.as_ref().map(|c| c.server_url.as_str()),
        |answer| server_url(answer).map(|url| url.as_str().trim_end_matches('/').to_owned()),
    )?;
    let printer_name = ask(
        input,
        output,
        "Printer name, as the app shows it",
        Some(
            existing
                .as_ref()
                .map_or(DEFAULT_PRINTER_NAME, |c| c.printer_name.as_str()),
        ),
        |answer| check_printer_name(answer).map(|()| answer.trim().to_owned()),
    )?;
    let queue = ask(
        input,
        output,
        "CUPS queue of the label printer (`lpstat -e` lists them)",
        Some(
            existing
                .as_ref()
                .map_or(DEFAULT_QUEUE, |c| c.queue.as_str()),
        ),
        |answer| check_queue(answer).map(|()| answer.to_owned()),
    )?;

    say(
        output,
        "\nThe agent signs in with its own token. On the server, run\n  \
         thuis admin agent-token --name print-agent --scope printing.agent\n\
         and paste the token it prints (it is not shown while you paste).\n",
    )?;
    let token = loop {
        say(output, "Agent token: ")?;
        let line = if hide_token {
            let _echo = EchoOff::new();
            read_line(input)?
        } else {
            read_line(input)?
        };
        if hide_token {
            say(output, "\n")?;
        }
        match Token::parse(&line) {
            Ok(token) => break token,
            Err(err) => say(output, &format!("{err}\n"))?,
        }
    };

    let mut config = existing.unwrap_or_else(|| Config::new(&server, &queue));
    config.server_url = server;
    config.printer_name = printer_name;
    config.queue = queue;
    config.save(config_path)?;
    token.save(token_path)?;
    say(
        output,
        &format!(
            "\nSaved {} and {} (readable by you only).\n\
             Print a test label without the server: thuis-print-agent test\n\
             Start the agent: thuis-print-agent run (or the systemd user unit)\n",
            config_path.display(),
            token_path.display()
        ),
    )
}

/// Asks until the answer passes `check`; an empty answer takes `default`.
fn ask(
    input: &mut impl BufRead,
    output: &mut impl Write,
    question: &str,
    default: Option<&str>,
    check: impl Fn(&str) -> Result<String, String>,
) -> Result<String, AgentError> {
    loop {
        let prompt = match default {
            Some(default) => format!("{question} [{default}]: "),
            None => format!("{question}: "),
        };
        output
            .write_all(prompt.as_bytes())
            .and_then(|()| output.flush())
            .map_err(|e| AgentError::Config(format!("cannot write to the terminal: {e}")))?;
        let line = read_line(input)?;
        let answer = line.trim();
        let answer = match (answer.is_empty(), default) {
            (true, Some(default)) => default,
            _ => answer,
        };
        match check(answer) {
            Ok(value) => return Ok(value),
            Err(problem) => {
                output
                    .write_all(format!("{problem}\n").as_bytes())
                    .map_err(|e| {
                        AgentError::Config(format!("cannot write to the terminal: {e}"))
                    })?;
            }
        }
    }
}

fn read_line(input: &mut impl BufRead) -> Result<String, AgentError> {
    let mut line = String::new();
    let read = input
        .read_line(&mut line)
        .map_err(|e| AgentError::Config(format!("cannot read the answer: {e}")))?;
    if read == 0 {
        return Err(AgentError::Config(
            "setup cancelled (no more input)".to_owned(),
        ));
    }
    Ok(line.trim_end_matches(['\n', '\r']).to_owned())
}

/// Turns terminal echo off (`stty -echo`) until dropped. Best effort.
struct EchoOff;

impl EchoOff {
    fn new() -> Self {
        stty("-echo");
        Self
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        stty("echo");
    }
}

fn stty(setting: &str) {
    let _ = Command::new("stty")
        .arg(setting)
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn setup_asks_checks_and_writes_private_files() {
        let dir = std::env::temp_dir().join(format!("thuis-print-agent-{}", uuid::Uuid::now_v7()));
        let config_path = dir.join("print-agent.toml");
        let token_path = dir.join("print-agent.token");
        let answers = "http://thuis.example.org\nhttps://thuis.example.org/\n\n-bad\nZTC-GK420d\nnope\nthuis_s_0123456789abcdefghijkl\n";
        let mut output = Vec::new();
        setup(
            &mut answers.as_bytes(),
            &mut output,
            &config_path,
            &token_path,
            false,
        )
        .unwrap();
        let said = String::from_utf8(output).unwrap();
        assert!(said.contains("must start with https://"), "{said}");
        assert!(said.contains("is not a CUPS queue name"), "{said}");
        assert!(said.contains("not an agent token"), "{said}");
        assert!(
            !said.contains("thuis_s_0123"),
            "the token is never echoed back"
        );

        let config = Config::load(&config_path).unwrap();
        assert_eq!(config.server_url, "https://thuis.example.org");
        assert_eq!(config.printer_name, DEFAULT_PRINTER_NAME);
        assert_eq!(config.queue, "ZTC-GK420d");
        assert_eq!(
            Token::load(&token_path).unwrap(),
            Token::parse("thuis_s_0123456789abcdefghijkl").unwrap()
        );
        for path in [&config_path, &token_path] {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // Running it again keeps the answers; running out of input stops.
        let mut output = Vec::new();
        setup(
            &mut "\nZebra\n\nthuis_s_abcdefghijklmnopqrstuv\n".as_bytes(),
            &mut output,
            &config_path,
            &token_path,
            false,
        )
        .unwrap();
        let config = Config::load(&config_path).unwrap();
        assert_eq!(config.server_url, "https://thuis.example.org");
        assert_eq!(config.printer_name, "Zebra");
        let cut_short = setup(
            &mut "\n".as_bytes(),
            &mut Vec::new(),
            &config_path,
            &token_path,
            false,
        );
        assert!(cut_short.is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
