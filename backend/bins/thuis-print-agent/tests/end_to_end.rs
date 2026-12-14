//! The print agent against the real application on a local port, with fake
//! `lp` and `lpstat` programs (never the real printer): a person prints, the
//! agent claims, "prints" and reports.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use thuis_kernel::SpaceRole;
use thuis_kernel::printing;
use thuis_print_agent::{AgentError, Config, Token};
use thuis_testkit::{TestApp, TestUser};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Not a real CUPS queue on any machine.
const QUEUE: &str = "thuis-test-queue";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("thuis-print-agent-e2e-{}", Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Files the fake `lp` wrote whose name starts with `prefix`.
    fn outputs(&self, prefix: &str) -> Vec<String> {
        let mut found: Vec<(PathBuf, String)> = fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(prefix))
            })
            .map(|p| {
                let text = fs::read_to_string(&p).unwrap();
                (p, text)
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, text)| text).collect()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A fake `lp` that saves its arguments and the label it is given.
fn recording_lp(scratch: &Scratch) -> PathBuf {
    let out = scratch.0.display();
    scratch.script(
        "lp",
        &format!(
            "n=$(date +%s%N)\nprintf '%s\\n' \"$@\" > \"{out}/args-$n\"\ncat > \"{out}/label-$n\"\necho \"request id is {QUEUE}-1 (1 file(s))\"\n"
        ),
    )
}

fn idle_lpstat(scratch: &Scratch) -> PathBuf {
    scratch.script(
        "lpstat",
        "echo \"printer $3 is idle.  enabled since Sun 13 Dec 2026 10:00:00\"\nprintf '\\tAlerts: none\\n'\n",
    )
}

struct Setup {
    app: TestApp,
    alice: TestUser,
    alice_token: String,
    admin: TestUser,
    home: Uuid,
    agent_token: String,
}

async fn household() -> Setup {
    let app = TestApp::new().await;
    let admin = app.db.admin("Walid").await;
    let alice = app.db.user("Alice").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, alice.id, SpaceRole::Editor, None)
        .await;
    app.db.grant_permission(alice.id, printing::PRINT).await;
    let alice_token = app.db.session(alice.id).await;
    let agent_token = app.db.agent_session(admin.id, &[printing::AGENT]).await;
    Setup {
        app,
        alice,
        alice_token,
        admin,
        home,
        agent_token,
    }
}

/// Writes the config and token files the way `setup` does and loads them
/// back the way `run` does.
fn agent_files(
    scratch: &Scratch,
    base_url: &str,
    lp: &Path,
    lpstat: &Path,
    token: &str,
) -> (Config, Token) {
    let mut config = Config::new(base_url, QUEUE);
    config.printer_name = "Zebra".to_owned();
    config.lp_command = lp.to_path_buf();
    config.lpstat_command = lpstat.to_path_buf();
    let config_path = scratch.0.join("conf").join("print-agent.toml");
    let token_path = scratch.0.join("conf").join("print-agent.token");
    config.save(&config_path).unwrap();
    Token::parse(token).unwrap().save(&token_path).unwrap();
    (
        Config::load(&config_path).unwrap(),
        Token::load(&token_path).unwrap(),
    )
}

async fn eventually<T, F, Fut>(what: &str, mut probe: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = probe().await {
            return value;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn print_test_label(s: &Setup, key: &str) -> Uuid {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/printing/jobs")
        .header(header::AUTHORIZATION, format!("Bearer {}", s.alice_token))
        .header(header::CONTENT_TYPE, "application/json")
        .header("idempotency-key", key)
        .body(axum::body::Body::from(
            json!({ "space_id": s.home, "source": { "type": "test" } }).to_string(),
        ))
        .unwrap();
    let response = s.app.request(request).await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text());
    response.value()["id"].as_str().unwrap().parse().unwrap()
}

async fn job(s: &Setup, id: Uuid) -> Value {
    s.app
        .get_as(&format!("/api/v1/printing/jobs/{id}"), &s.alice_token)
        .await
        .value()
}

async fn ready(s: &Setup) -> Value {
    eventually("the printer to be ready", || async {
        let status = s
            .app
            .get_as("/api/v1/printing/status", &s.alice_token)
            .await
            .value();
        (status["ready"] == true).then_some(status)
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_agent_prints_what_people_send_once() {
    let s = household().await;
    let server = s.app.serve_locally().await;
    let scratch = Scratch::new();
    let lp = recording_lp(&scratch);
    let lpstat = idle_lpstat(&scratch);
    let (config, token) = agent_files(&scratch, &server.base_url, &lp, &lpstat, &s.agent_token);

    let shutdown = CancellationToken::new();
    let agent = tokio::spawn(thuis_print_agent::run(config, token, shutdown.clone()));
    let status = ready(&s).await;
    assert_eq!(status["printer"]["name"], "Zebra");
    let printer: Uuid = status["printer"]["id"].as_str().unwrap().parse().unwrap();

    // A label that waited too long is never printed.
    let stale = s
        .app
        .db
        .print_job_created_at(
            s.home,
            printer,
            s.alice.id,
            Utc::now() - chrono::Duration::minutes(3),
        )
        .await;

    let id = print_test_label(&s, "e2e-1").await;
    let done = eventually("the label to print", || async {
        let job = job(&s, id).await;
        (job["status"] != "queued" && job["status"] != "sent").then_some(job)
    })
    .await;
    assert_eq!(done["status"], "printed", "{done}");

    let labels = scratch.outputs("label-");
    assert_eq!(labels.len(), 1, "printed once");
    assert!(
        labels[0].starts_with("^XA\n^MTD\n^PW812\n^LL1218\n"),
        "{}",
        labels[0]
    );
    assert!(labels[0].trim_end().ends_with("^XZ"));
    let args = scratch.outputs("args-");
    let args: Vec<&str> = args[0].lines().collect();
    assert_eq!(args.len(), 8, "{args:?}");
    assert_eq!(args[..5], ["-d", QUEUE, "-o", "raw", "-o"]);
    assert_eq!(args[6..], ["-t", &format!("thuis-{id}")]);
    // CUPS cancels it rather than print it after the label expired (two
    // minutes after it was asked for).
    let cancel_after: u64 = args[5]
        .strip_prefix("job-cancel-after=")
        .unwrap()
        .parse()
        .unwrap();
    assert!((60..=120).contains(&cancel_after), "{cancel_after}");

    // A second one while connected arrives through the stream at once.
    let second = print_test_label(&s, "e2e-2").await;
    eventually("the second label", || async {
        (job(&s, second).await["status"] == "printed").then_some(())
    })
    .await;
    assert_eq!(scratch.outputs("label-").len(), 2);

    // The heartbeat reported the queue, the stale job stayed unprinted,
    // and Alice was told.
    let (queue, queue_state, detail): (String, String, Option<String>) = sqlx::query_as(
        "SELECT queue, queue_state, queue_detail FROM printing.printers WHERE id = $1",
    )
    .bind(printer)
    .fetch_one(s.app.db.superuser())
    .await
    .unwrap();
    assert_eq!((queue.as_str(), queue_state.as_str()), (QUEUE, "idle"));
    assert!(detail.unwrap().contains("is idle"));
    assert_eq!(s.app.db.print_job_status(stale).await, "queued");
    assert_eq!(job(&s, stale).await["status"], "expired");
    let told: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM core.notifications WHERE user_id = $1 AND kind = 'printing.job_printed'",
    )
    .bind(s.alice.id)
    .fetch_one(s.app.db.superuser())
    .await
    .unwrap();
    assert_eq!(told, 2);

    shutdown.cancel();
    let stopped = tokio::time::timeout(Duration::from_secs(10), agent).await;
    assert!(matches!(stopped, Ok(Ok(Ok(())))), "{stopped:?}");
    drop(server);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_printer_error_is_reported_as_failed() {
    let s = household().await;
    let server = s.app.serve_locally().await;
    let scratch = Scratch::new();
    let lp = scratch.script(
        "lp",
        "cat > /dev/null\necho \"lp: Error - The printer or class does not exist.\" >&2\nexit 1\n",
    );
    let lpstat = idle_lpstat(&scratch);
    let (config, token) = agent_files(&scratch, &server.base_url, &lp, &lpstat, &s.agent_token);
    let shutdown = CancellationToken::new();
    let agent = tokio::spawn(thuis_print_agent::run(config, token, shutdown.clone()));
    ready(&s).await;

    let id = print_test_label(&s, "fails").await;
    let done = eventually("the failure", || async {
        let job = job(&s, id).await;
        (job["status"] == "failed").then_some(job)
    })
    .await;
    assert_eq!(
        done["error"],
        "lp: Error - The printer or class does not exist."
    );

    shutdown.cancel();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(10), agent).await,
        Ok(Ok(Ok(())))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_label_for_a_printer_that_is_off_fails_instead_of_printing_later() {
    let s = household().await;
    let server = s.app.serve_locally().await;
    let scratch = Scratch::new();
    let lp = recording_lp(&scratch);
    // What lpstat says while the Zebra is switched off: CUPS would still
    // take the label and print it when the printer comes back.
    let lpstat = scratch.script(
        "lpstat",
        "echo \"printer $3 is idle.  enabled since Sun 13 Dec 2026 10:00:00\"\n\
         printf '\\tWaiting for printer to become available.\\n\\tAlerts: offline-report\\n'\n",
    );
    let (config, token) = agent_files(&scratch, &server.base_url, &lp, &lpstat, &s.agent_token);
    let shutdown = CancellationToken::new();
    let agent = tokio::spawn(thuis_print_agent::run(config, token, shutdown.clone()));
    let status = eventually("the printer to register", || async {
        let status = s
            .app
            .get_as("/api/v1/printing/status", &s.alice_token)
            .await
            .value();
        (status["printer"]["queue_state"] == "offline").then_some(status)
    })
    .await;
    assert_eq!(status["ready"], false, "{status}");

    let id = print_test_label(&s, "while-off").await;
    let done = eventually("the label to fail", || async {
        let job = job(&s, id).await;
        (job["status"] != "queued" && job["status"] != "sent").then_some(job)
    })
    .await;
    assert_eq!(done["status"], "failed", "{done}");
    let error = done["error"].as_str().unwrap();
    assert!(
        error.starts_with("the printer is off or not connected"),
        "{error}"
    );
    assert!(scratch.outputs("label-").is_empty(), "nothing went to CUPS");

    shutdown.cancel();
    let stopped = tokio::time::timeout(Duration::from_secs(10), agent).await;
    assert!(matches!(stopped, Ok(Ok(Ok(())))), "{stopped:?}");
    drop(server);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_agent_stops_when_its_token_is_refused() {
    let s = household().await;
    let server = s.app.serve_locally().await;
    let scratch = Scratch::new();
    let lp = recording_lp(&scratch);
    let lpstat = idle_lpstat(&scratch);

    // A person's token is not an agent's.
    let person = s.app.db.session(s.admin.id).await;
    let (config, token) = agent_files(&scratch, &server.base_url, &lp, &lpstat, &person);
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        thuis_print_agent::run(config.clone(), token, CancellationToken::new()),
    )
    .await
    .unwrap();
    let err = result.unwrap_err();
    assert!(matches!(err, AgentError::Unauthorized(_)), "{err}");
    assert_eq!(err.exit_code(), 78);

    // A revoked agent token stops a running agent at its next reconnect.
    let (_, token) = agent_files(&scratch, &server.base_url, &lp, &lpstat, &s.agent_token);
    let agent = tokio::spawn(thuis_print_agent::run(
        config,
        token,
        CancellationToken::new(),
    ));
    ready(&s).await;
    s.app.db.revoke_sessions(s.admin.id).await;
    let stopped = tokio::time::timeout(Duration::from_secs(20), agent)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(stopped, Err(AgentError::Unauthorized(_))),
        "{stopped:?}"
    );
    assert!(scratch.outputs("label-").is_empty());
}
