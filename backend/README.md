# Thuis backend

The server behind Thuis, the household home platform. It started as the
inventory app "Voorraad". The server is a single Rust binary, `thuis`: a
modular monolith on axum, tokio and sqlx, backed by PostgreSQL 18, with
an OpenAPI 3.1 contract from which the iOS client is generated.

Every row belongs to a **space**: a personal space per person, or a shared
space (for example "Home"). Access is allowed when the person is the
household admin, or when both of these hold:

* they have the permission (`returns.write`);
* their role in that space is high enough (viewer reads, editor writes,
  owner manages).

The check runs in Rust first, so errors can say why. PostgreSQL row-level
security enforces it again (`FORCE`, `core.can_access`). The API connects
as `thuis_app`, a role that owns nothing and cannot bypass it.

Design: `docs/architecture.html`. How to work here: **`CONVENTIONS.md`**
(module guide, migration ranges, ScopedDb vs SystemDb, errors, tests, area
map).

## Layout

```
bins/thuis/              the server binary: serve | migrate | verify | healthcheck | openapi | admin ...
bins/thuis-print-agent/  the print agent, run on the label printer's computer
crates/kernel/           thuis_kernel: Actor, access rules, config, errors, Module trait, areas
crates/db/               thuis_db: pool, ScopedDb, SystemDb, migration runner, role bootstrap
crates/api/              thuis_api: router, problem JSON, auth + ScopedDb extractors, OpenAPI,
                         and the admin web console (src/console/, HTML under /admin)
crates/testkit/          thuis_testkit: per-test databases, fixtures, FakeClock, TestApp
migrations/kernel/       core schema (versions 1000-1999)
deploy/                  Docker images, thuis-backup, TrueNAS compose, print agent install, runbook
scripts/                 dev-db.sh, dev-seed.sh, sqlx-prepare.sh, ci.sh, db-bootstrap.sh
.sqlx/                   offline query metadata (commit it)
```

CI is `.github/workflows/backend.yml` at the repository root.

Modules (`modules/inventory`, `modules/returns`, ...) are added as their own
crates; see CONVENTIONS.md §3.

## Quick start

You need Rust 1.97+ (edition 2024), Docker, and sqlx-cli 0.9:

```sh
cargo install sqlx-cli --version 0.9.1 --no-default-features --features postgres,rustls
```

Then:

```sh
cd backend

# 1. Database: postgres:18 in a container on 127.0.0.1:55433. This creates
#    the roles and thuis_dev, then applies migrations.
scripts/dev-db.sh start

# 2. Environment for running the server against it.
eval "$(scripts/dev-db.sh env)"

# 3. Migrate. `serve` also does this at start-up when
#    THUIS_MIGRATION_DATABASE_URL is set.
cargo run -p thuis -- migrate

# 4. The first person, as household admin.
cargo run -p thuis -- admin create-user --name "Walid" --admin

# 5. Serve on http://127.0.0.1:8080.
cargo run -p thuis -- serve
curl -s localhost:8080/healthz
curl -s localhost:8080/readyz
curl -s localhost:8080/api/openapi.json | head
# The admin console: open the link this prints, in the browser to use.
cargo run -p thuis -- admin login-link          # then http://127.0.0.1:8080/admin
# (scripts/dev-seed.sh makes a separate, filled database to look around in.)

# 6. Check: migrations applied, row counts, and that the API's database
#    role cannot bypass row-level security. The weekly restore test uses
#    this too.
cargo run -p thuis -- verify

# 7. Test. Each test gets its own throwaway database in the same container.
cargo test --workspace
```

Everything CI runs (fmt, clippy `-D warnings`, `.sqlx` freshness, tests).
In CI, set `PGHOST`/`PGPORT`/`PGUSER`/`PGPASSWORD` to a postgres:18
service's superuser and `ci.sh` prepares it with `scripts/db-bootstrap.sh`:

```sh
scripts/ci.sh
```

## Environment variables

Every variable is checked at start-up; a bad value stops the program with
the variable's name. Secrets are never in a variable: the `*_FILE` ones
point to files (`/run/secrets/...` in compose). Production values are in
`deploy/truenas/compose.yaml` and `thuis.env` (`deploy/truenas/.env.example`).

**`thuis serve`, `migrate`, `verify`** (the server):

| Variable | Default | What it does |
|---|---|---|
| `THUIS_DATABASE_URL` | required | connection as `thuis_app`, the role the API runs as (RLS applies) |
| `THUIS_DATABASE_URL_FILE` | instead of the above | absolute path of a file holding that URL (a Docker secret; the NAS deployment uses this, so no password is in a container's environment). Setting both is an error |
| `THUIS_MIGRATION_DATABASE_URL` | unset | connection as `thuis_owner`; `migrate` needs it, `serve` migrates first when it is set |
| `THUIS_MIGRATION_DATABASE_URL_FILE` | instead of the above | a file holding that URL, as above |
| `THUIS_PUBLIC_ORIGIN` | required | the public origin (`https://thuis.wystudio.be`): links, cookies, CSRF `Origin` check, OIDC callback |
| `THUIS_FILES_DIR` | required | absolute directory for stored files (blobs and temp files) |
| `THUIS_BIND` | `127.0.0.1:8080` | listen address (`0.0.0.0:8080` in Docker); `thuis healthcheck` probes it |
| `THUIS_DB_MAX_CONNECTIONS` | 10 | database pool size, 1-100 |
| `THUIS_LOG` | `info,sqlx::postgres::notice=warn` | tracing filter |
| `THUIS_LOG_FORMAT` | `json` | `json` or `pretty` |
| `THUIS_FILES_MAX_MB` | 50 | largest accepted upload, in MiB, 1-1024 |
| `THUIS_MASTER_KEY_FILE` | unset (no secrets at rest) | file with the encryption key: 32 bytes, or 64 hex characters per line (first line encrypts, later ones only decrypt) |
| `THUIS_OIDC_ISSUER` | unset = Pocket ID sign-in off (login links still work) | the Pocket ID issuer URL |
| `THUIS_OIDC_CLIENT_ID` | with the issuer | the OIDC client id Pocket ID gave Thuis |
| `THUIS_OIDC_CLIENT_SECRET_FILE` | with the issuer | file holding that client's secret |
| `THUIS_OIDC_INTERNAL_URL` | the issuer | where the server fetches discovery and keys (`http://pocket-id:1411`); the issuer must still match |
| `THUIS_OIDC_APP_REDIRECT_URIS` | `thuis://auth/callback` | comma-separated redirect URIs the iPhone app may use, matched exactly |
| `THUIS_POCKET_ID_URL` | unset = no account creation | Pocket ID's admin API; invites then create the newcomer's Pocket ID account |
| `THUIS_POCKET_ID_API_KEY_FILE` | with the URL | file holding a Pocket ID API key (`users:write`, `users:login-codes`) |
| `THUIS_AUTH_RATE_BURST` | 30 | public sign-in requests one address may make at once |
| `THUIS_AUTH_RATE_PER_MINUTE` | 30 | how fast that allowance refills |
| `THUIS_TRUSTED_PROXIES` | `private` | whose `CF-Connecting-IP` / `X-Forwarded-For` is believed for that limit: `private` (peers on loopback and private networks, such as cloudflared on the Docker network), `none`, or a comma-separated list of addresses and CIDRs. A request from anyone else counts under its own address. IPv6 clients count per /64 |
| `THUIS_JOB_WORKERS` | 2 | job workers in this process, 0-32 (0 runs no jobs) |
| `THUIS_SSE_MAX_STREAMS_PER_PERSON` | 5 | open event streams per person, 1-100; a new one closes their oldest |
| `THUIS_SSE_REFRESH_SECONDS` | 30 | how often an open stream re-reads its person's spaces, 1-30 |
| `THUIS_APNS_KEY_FILE` | unset = no push | the Apple push key (`.p8`) |
| `THUIS_APNS_KEY_ID` | with the key | its 10-character key id |
| `THUIS_APNS_TEAM_ID` | with the key | the 10-character Apple team id |
| `THUIS_APNS_TOPIC` | with the key | the app's bundle id |

The three OIDC client settings come together, and so do the four
`THUIS_APNS_*`; a partial set is a start-up error.

**`thuis-print-agent`** (on the printer's computer; most settings are in
its `print-agent.toml`, see `deploy/print-agent/README.md`):

| Variable | Default | What it does |
|---|---|---|
| `THUIS_PRINT_AGENT_CONFIG` | `~/.config/thuis/print-agent.toml` | the config file (same as `--config`) |
| `THUIS_PRINT_AGENT_TOKEN_FILE` | `print-agent.token` next to the config | the agent token file (same as `--token-file`) |
| `THUIS_PRINT_AGENT_LOG` | `info` | log filter |

**`thuis-backup`** (the backup image, `deploy/backup/`):

| Variable | Default | What it does |
|---|---|---|
| `THUIS_DB_NAME` | `thuis` | the Thuis database (the restore test runs `thuis verify` on it) |
| `THUIS_BACKUP_DATABASES` | `$THUIS_DB_NAME` (`thuis pocketid` in compose) | every database to dump |
| `THUIS_BACKUP_PGPASSWORD_FILE` | `/run/secrets/thuis_backup_password` | password of the `thuis_backup` role |
| `THUIS_REPORT_URL` | `http://thuis-api:8080/api/v1/system/backup-reports` | where each run is reported |
| `THUIS_AGENT_TOKEN_FILE` | `/run/secrets/backup_agent_token` | agent token with `system.backup_report` |
| `THUIS_KEEP_RECENT_HOURS` | 48 | keep every dump this many hours |
| `THUIS_KEEP_DAILY` | 30 | then one a day for this many days |
| `THUIS_KEEP_MONTHLY` | 12 | then one a month for this many months |
| `THUIS_KEEP_PREDUMP_DAYS` | 30 | keep the dumps taken before migrations this long |
| `THUIS_CHECK_SUBSET` | `5%` | share of the off-site data `restic check` reads each week |
| `THUIS_RESTORE_TEST_PORT` | 55432 | port of the throwaway Postgres in the restore test |
| `THUIS_RESTORE_TEST_LOG` | `warn` | `THUIS_LOG` for `thuis verify` in the restore test |
| `THUIS_BACKUP_CRONTAB`, `THUIS_BACKUP_LIB` | the image's paths | the schedule and scripts (for tests) |

**Deployment** (`thuis.env`, read by `compose.yaml`; see `deploy/README.md`):

| Variable | Default | What it does |
|---|---|---|
| `THUIS_IMAGE`, `THUIS_BACKUP_IMAGE` | required | the `sha-<commit>` images to run (never `latest`) |
| `THUIS_OIDC_CLIENT_ID` | empty = no sign-in | set: compose passes the OIDC settings and the secret file |
| `THUIS_POCKET_ID_API` | empty | `on`: compose passes the Pocket ID admin API URL and key file |
| `THUIS_APNS_KEY_ID`, `THUIS_APNS_TEAM_ID`, `THUIS_APNS_TOPIC` | empty = no push | set: compose passes them and the `.p8` key file |
| `THUIS_HOST_CONFIG_DIR`, `THUIS_HOST_POSTGRES_DIR`, `THUIS_HOST_FILES_DIR`, `THUIS_HOST_BACKUPS_DIR` | the TrueNAS datasets | folders on the NAS |
| `THUIS_UID`, `THUIS_GID` | 568 | the user every container runs as (TrueNAS apps) |
| `THUIS_TUNNEL_NETWORK` | `ix-cloudflared_default` | cloudflared's Docker network |
| `THUIS_OWNER_PASSWORD_FILE`, `THUIS_APP_PASSWORD_FILE`, `THUIS_BACKUP_PASSWORD_FILE` | `/run/secrets/...` | role passwords for the Postgres init scripts (`deploy/postgres/initdb/`; `THUIS_OWNER_PASSWORD`/`THUIS_APP_PASSWORD` in dev) |

**Development and tests:**

| Variable | Default | What it does |
|---|---|---|
| `THUIS_TEST_DATABASE_URL` | `.cargo/config.toml` (the dev container's superuser) | where tests create their throwaway databases |
| `THUIS_TEST_KEEP_DB` | unset | set: a test's database is kept after it ends, for inspection |
| `THUIS_TEST_THREADS` | one per CPU | `scripts/ci.sh`: parallel tests |
| `THUIS_DEV_DB_NAME` | `thuis_dev` | `scripts/dev-db.sh`: the database to use in the dev container |
| `THUIS_DEV_DB_PORT`, `THUIS_DEV_DB_CONTAINER`, `THUIS_DEV_DB_IMAGE` | 55433, `thuis-dev-db`, `postgres:18` | `scripts/dev-db.sh`: the dev container |
| `THUIS_LOCAL_API_PORT`, `THUIS_LOCAL_POCKET_ID_PORT`, `THUIS_LOCAL_TEST_DIR` | 18180, 18181, a temp dir | `deploy/local/run-local-test.sh` |

## Endpoints

| Method | Path | |
|---|---|---|
| GET | `/healthz` | liveness: the process is up |
| GET | `/readyz` | readiness: the database answers, no migration is pending or failed, and no newer version has migrated the database (503 otherwise; `newer_migrations` lists what this binary does not know) |
| GET | `/api/openapi.json` | OpenAPI 3.1 document |
| GET | `/` | redirects to `/admin` |
| GET, POST | `/admin`, `/admin/...` | the admin web console (HTML for the household admin's web session; CONVENTIONS.md §13): overview, people and invites, spaces, presets, system, printing, my account |
| GET | `/admin/sign-in` | the console's sign-in page: one button to `/auth/login` that comes back to the page asked for (without Pocket ID: how to get a login link instead) |
| POST | `/admin/sign-out` | ends this browser's console session (`_csrf` form field) and goes to the sign-in page; a session that already ended just clears the cookie |
| GET | `/admin/assets/{file}` | the console's CSS, script and vendored htmx (hashed names, cached for a year) |
| GET | `/api/v1/me` | the signed-in person: user, session, spaces with roles, permissions, visible modules, allowed `?scope=` values |
| GET | `/auth/login` | start signing in with Pocket ID (web console; `client=app` + PKCE for the iPhone app) |
| GET | `/auth/callback` | finish signing in: cookie session (web) or a one-time code for the app |
| GET, POST | `/invite/{code}` | open an invite (the QR code's URL): sign in carrying it. A newcomer's invite with Pocket ID's admin API on first shows a Continue page in a browser (the POST makes their account and one-time code, for this browser only; another browser gets 409) |
| GET, POST | `/auth/link/{code}` | break-glass login link (`thuis admin login-link`): confirm page, then a console session |
| POST | `/auth/logout` | sign out from a plain HTML form (`_csrf`) |
| POST | `/api/v1/auth/token` | the app swaps its one-time code (+ PKCE verifier) for a bearer session |
| POST | `/api/v1/auth/logout` | end this session (and remove the cookie) |
| GET | `/api/v1/auth/csrf` | the CSRF token the console sends as `X-CSRF-Token` |
| GET | `/api/v1/sessions` | signed-in devices: your own, or a person's (admin) |
| DELETE | `/api/v1/sessions/{id}` | sign a device out (own, or anyone's for the admin) |
| PUT | `/api/v1/sessions/current/push` | register this app session's APNs token |
| POST, GET | `/api/v1/invites` | make an invite (admin): someone new or link an existing person; list open ones |
| DELETE | `/api/v1/invites/{id}` | revoke an open invite (admin) |
| GET | `/api/v1/invites/{id}/qr.svg` | the invite's QR code (admin, while open) |
| POST, GET | `/api/v1/files` | upload a file into a space (raw body, name in `X-File-Name`), list files |
| GET, PATCH, DELETE | `/api/v1/files/{id}` | a file's details, rename, delete (kept 30 days) |
| GET | `/api/v1/files/{id}/content` | download (attachment, `ETag` = SHA-256) |
| POST, GET, DELETE | `/api/v1/links`, `/api/v1/links/{id}` | link two records of one space, list a record's links, unlink |
| GET | `/api/v1/audit` | the audit log (admin) |
| GET | `/api/v1/system/status` | health checks: backups, storage, file clean-up (admin) |
| POST | `/api/v1/system/backup-reports` | thuis-backup reports a run (agent token with `system.backup_report`) |
| GET, PUT, DELETE | `/api/v1/settings/global/...`, `/settings/spaces/{space_id}/...`, `/settings/me/...` | household, space and personal settings |
| GET, POST | `/api/v1/spaces` | the spaces you can see (`?scope=mine\|shared\|all`); create a shared space (admin) |
| GET, PATCH, DELETE | `/api/v1/spaces/{id}` | a space; rename, soft-delete (owners and the admin) |
| POST | `/api/v1/spaces/{id}/restore`, `/purge` | bring back or remove a deleted space for good (admin) |
| GET, POST | `/api/v1/spaces/{id}/members` | members; add someone with a role and an optional end date |
| PATCH, DELETE | `/api/v1/spaces/{id}/members/{user_id}` | change a member's role or end date; remove them |
| POST | `/api/v1/spaces/{id}/leave` | leave a shared space |
| GET, POST | `/api/v1/people` | the household's people; add a person (admin) |
| GET, PATCH | `/api/v1/people/{id}` | a person; change name, language or preset (admin) |
| POST | `/api/v1/people/{id}/deactivate`, `/reactivate` | stop or allow a person's sign-in (admin); deactivating signs them out everywhere and cancels their open invites |
| PUT, DELETE | `/api/v1/people/{id}/admin` | make or unmake a household admin (admin) |
| GET | `/api/v1/people/{id}/permissions` | a person's preset, extra grants and effective permissions (admin) |
| PUT, DELETE | `/api/v1/people/{id}/permissions/{key}` | grant or revoke an extra permission (admin) |
| GET | `/api/v1/permissions` | every registered permission (admin) |
| GET, PUT | `/api/v1/presets`, `/api/v1/presets/{id}` | permission presets: Partner, Kid, House-sitter (admin) |
| GET | `/api/v1/events` | live events for the signed-in person (Server-Sent Events) |
| GET | `/api/v1/notifications`, `/notifications/unread-count` | your notifications, newest first; how many are unread |
| POST | `/api/v1/notifications/{id}/read`, `/notifications/read-all` | mark read |
| GET | `/api/v1/jobs`, `/api/v1/jobs/{id}` | background jobs (admin) |
| POST | `/api/v1/jobs/{id}/cancel`, `/retry` | cancel or re-run a job (admin) |
| POST | `/api/v1/printing/jobs` | queue a label (`Idempotency-Key`; test label, image, or raw ZPL for the admin) |
| GET | `/api/v1/printing/jobs/{id}` | a print job's live status |
| POST | `/api/v1/printing/jobs/{id}/cancel` | cancel a label not yet sent to the printer |
| GET | `/api/v1/printing/status` | whether a label sent now would print |
| GET | `/api/v1/printing/agent/stream` | the print agent's event stream (agent token with `printing.agent`) |
| POST | `/api/v1/printing/agent/heartbeat`, `/agent/jobs/{id}/claim`, `/agent/jobs/{id}/result` | the print agent registers its printer, claims a job, reports how it went. Taking over a printer bound to another person's still-valid agent is a 409 (admins may) |

Authentication uses `Authorization: Bearer <token>` for app and agent
sessions, and the `__Host-thuis_session` cookie for web-console sessions
only (plain `thuis_session` on a local `http://` origin, where browsers
refuse `__Host-` cookies).
Agent tokens (print agent, backup) work only on agent routes. A request
that changes something with the cookie needs `X-CSRF-Token` and our
`Origin`. Errors are RFC 9457 `application/problem+json` with a stable
`code`.

`/api/openapi.json` is the full contract (`thuis openapi` prints it
without a server). Who owns what, and how the areas call each other, is in
the AREA MAP in CONVENTIONS.md §11; how sign-in, invites and the first
admin's bootstrap work is in its identity notes; the production runbook is
`deploy/README.md`.
