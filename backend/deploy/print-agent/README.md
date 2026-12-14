# The print agent

`thuis-print-agent` runs on the computer the label printer (Zebra GK420d,
4×6 labels) is plugged into. It keeps a connection to the Thuis server,
takes the household's print jobs, prints them through CUPS (`lp -d <queue>
-o raw`), and reports back. It sends a heartbeat every 20 seconds with what
`lpstat` says, so the app knows whether a label sent now would print.

It needs: Linux with CUPS and a queue for the printer (the GK420d's is
`ZTC-GK420d`), and HTTPS access to the Thuis server. It uses rustls, not
OpenSSL.

## Install

1. Build it and put it on the path:

   ```sh
   cargo build --release -p thuis-print-agent
   install -m 0755 target/release/thuis-print-agent ~/.local/bin/
   ```

2. Make a token on the server (the household admin, once). It is printed
   once; copy it:

   ```sh
   thuis admin agent-token --name print-agent --scope printing.agent
   ```

   The token can only do the agent's job (`printing.agent`): register the
   printer, receive and claim jobs, report results. It cannot read
   anyone's data.

3. On the printer's computer, answer the questions (server address,
   printer name, CUPS queue, the token):

   ```sh
   thuis-print-agent setup
   ```

   This writes `~/.config/thuis/print-agent.toml` and
   `~/.config/thuis/print-agent.token`, both readable by you only. The
   agent refuses to start if the token file is readable by others.

4. Check the printer without the server: `thuis-print-agent test` prints a
   test label (`--dry-run` shows the printer commands instead).

5. Run it as a user service, also when nobody is logged in:

   ```sh
   mkdir -p ~/.config/systemd/user
   cp deploy/print-agent/thuis-print-agent.service ~/.config/systemd/user/
   systemctl --user daemon-reload
   systemctl --user enable --now thuis-print-agent
   sudo loginctl enable-linger "$USER"
   ```

   Logs: `journalctl --user -u thuis-print-agent -f`.

In the app, Print shows the printer as ready within 20 seconds. Print a
test label from the app to check the whole path.

## Day to day

* A label waits at most 2 minutes for the printer. If the computer is off
  longer, the label is not printed later (it shows as "Not printed"); print
  it again.
* Before each label the agent asks CUPS (`lpstat`) about the printer. If
  the printer is off or unplugged, the queue is stopped, or the queue is
  gone, the label fails at once with that reason, rather than waiting in
  CUPS and printing whenever the printer comes back. The label goes to `lp`
  with `-o job-cancel-after=<seconds>` (what is left of its 2 minutes), so
  if the printer goes off just after, CUPS cancels it instead of printing
  it hours later. "Printed" means CUPS took the label while the printer was
  ready; it cannot see paper jams.
* The agent reconnects by itself (exponential backoff with jitter, up to a
  minute between tries). Answers from something in front of the server (a
  Cloudflare block or challenge page, a proxy error) count as "cannot
  reach the server" too, whatever their status.
* Exit code 78 means the config or the token is wrong, or the token was
  revoked: the Thuis server itself answered 401 or 403 (a problem
  document). systemd does not restart it then. Make a new token and run
  `thuis-print-agent setup` again, then
  `systemctl --user restart thuis-print-agent`.
* To replace the computer: set up the new one with its own token (made by
  the same admin, or by any admin); the printer follows the agent that
  registered it last. An agent whose token belongs to another non-admin
  person cannot take a printer over while the old agent's token is still
  valid (the heartbeat gets 409): revoke the old token on the server
  first.

## Files and settings

| What | Where |
|---|---|
| Config | `~/.config/thuis/print-agent.toml` (`$XDG_CONFIG_HOME` respected), or `--config` / `THUIS_PRINT_AGENT_CONFIG` |
| Token | `print-agent.token` next to the config, or `--token-file` / `THUIS_PRINT_AGENT_TOKEN_FILE` |
| Log level | `THUIS_PRINT_AGENT_LOG` (default `info`) |

`print-agent.toml`:

```toml
server_url = "https://thuis.example.org"   # https only (http only to localhost)
printer_name = "Label printer"             # as the app shows it
queue = "ZTC-GK420d"                       # `lpstat -e` lists queues
model = "gk420d"
# lp_command = "lp"                        # for tests: a fake lp
# lpstat_command = "lpstat"
```
