# Thuis backend conventions

Rules for everyone working on `backend/`. The design behind them is in
`docs/architecture.html`; this file is the how-to. If code and this file
disagree, fix one of them in the same change.

## 1. Layout and dependency rules

```
bins/thuis        the binary: serve, migrate, verify, admin, openapi
bins/thuis-print-agent  the print agent next to the label printer: an HTTPS
                  client of the printing API (no thuis-kernel, no thuis-db)
  └─ thuis-api    axum router, AppState, extractors, problem JSON, OpenAPI,
                  the admin web console under /admin (§13)
       └─ thuis-kernel   domain: Actor, access rules, config, errors, Module trait, areas
            └─ thuis-db  pool, ScopedDb, SystemDb, migration runner, role bootstrap
modules/<key>     one crate per module (inventory, returns, ...): depends on
                  thuis-kernel and thuis-api, NEVER on thuis-db
thuis-testkit     dev-dependency of everything: TestDb, fixtures, FakeClock, TestApp
```

* A module crate reaches the database only through the `ScopedDb` its
  handlers receive (`thuis_api::Db`). `crates/testkit/tests/architecture.rs`
  fails the build if `modules/*` (or the demo module) names `thuis-db`,
  `SystemDb`, a pool or connection type, a database URL or `std::env`,
  `extensions_mut`, `SessionContext`, or runs `set_config`,
  `current_setting`, `app.*` settings or `SET ROLE` / `SET SESSION`. That
  check is textual: review module SQL that is built at runtime.
* `thuis_kernel::db` re-exports `ScopedDb`, `ScopedTx`, `SessionContext`,
  `TxOptions`, `Isolation`, `DbError`. That is the whole database surface
  modules see.
* `Database` (the pool) lives privately in `AppState` (`pub(crate) fn db()`),
  in `Boot` (kernel start hooks), and in the binary. Nothing hands it to a
  module.
* Database URLs never reach `AppState` or `Boot`: `Config` holds HTTP,
  storage and log settings only. The binary loads `DbConfig` separately,
  migrates, and drops the owner URL before serving.
* `Actor` fields are private; read them with `user_id()`, `is_admin()`,
  `permissions()`, `session_kind()`, `display_name()`, `locale()`,
  `session_id()`. Only the kernel builds an `Actor` (from a session), and the
  request cache that `Auth` reads is a type private to `thuis-api`, so no
  module or middleware can make a request look like someone else's.

## 2. ScopedDb and SystemDb

| | `ScopedDb` | `SystemDb` |
|---|---|---|
| Who | a person (from `Auth`), or background work acting as one (`kernel::acting`) | the kernel itself |
| How to get it | `Db(db): Db` extractor, or `TestDb::scoped` | `state.db().system()` (api crate), `boot.db.system()` (start hooks), `TestDb::system` |
| Session settings | `app.user_id`, `app.is_admin`, `app.system='off'` | `app.system='on'`, no user, not admin |
| Row-level security | full: `core.can_access(space, write)` | kernel tables open (users, sessions, invites, space_members, jobs, events, status, ...); **space-scoped tables (`core.files`, `core.entity_links`, every module table) stay closed**: `can_access` ignores `app.system` |
| Use for | everything done on behalf of a person | sign-in, session lookup, invites, job claiming, outbox dispatch, member management after a Rust owner check |

Rules:

1. Both set their context with `set_config(..., true)`: transaction-local.
   Always `begin()`, work on `&mut *tx`, `commit()`. A dropped transaction
   rolls back, which is what you want on `?`.
2. Never run SQL on the raw pool. A raw `thuis_app` connection has no context
   and sees nothing (tested), but that is the backstop, not the design.
3. `SystemDb` is not a superuser. It cannot read files or module rows. If
   kernel code needs a person's rows, act as that person with a `ScopedDb`.
4. `SystemDb::begin_inspect()` (read-only, sees everything because it sets
   admin) exists for `thuis verify`. Don't use it elsewhere.
5. `ScopedDb::begin_with(TxOptions { isolation, read_only })` sets the
   transaction mode before the context (Postgres refuses it after the first
   query). `TxOptions::SERIALIZABLE` for check-then-write flows (a state
   transition, "re-print within ten minutes"), `TxOptions::READ_ONLY` for
   reads that must not write. Retry on 503 (`40001`).
6. Permission checks happen in Rust first, so the error can say why:
   `actor.require_permission("returns.write")?`, then the space role. RLS
   is the backstop that holds when a query forgets its filter.
7. The app GUCs (`app.user_id`, `app.is_admin`, `app.system`) are trusted
   because only our code sets them. Never build SQL from user input, and
   never accept a user id or admin flag from a request. Postgres cannot stop
   a statement inside the transaction from calling `set_config` itself, so
   this rests on the architecture test and review.
8. The pool checks its login on every new connection: `serve` refuses to
   start, and `Database::connect` refuses connections, when the role is a
   superuser, has BYPASSRLS, is a member of `thuis_owner` or a privileged
   role, or owns anything (`thuis_db::role::check`, also in `thuis verify`).

**Background work** (`thuis_kernel::acting`). Jobs, event subscribers and
scheduled work have no request, so they act as someone, never as
`SystemDb` on module rows:

* A job acts as its `created_by`, an event subscriber as the event's
  `actor_id`. Re-check that person first with `acting::as_person(&mut
  system_tx, id)`: `None` (disabled or gone) means the work is dropped, and
  the admin flag is read again, not trusted from the row.
* Scheduled and system work (reminders across all spaces, the soft-delete
  purge) acts as the seeded system identity: `acting::system()`, user
  `acting::SYSTEM_USER_ID` ("Thuis", `kind = 'system'`, disabled, cannot
  sign in) with admin rights. Its writes are stamped with that id, so the
  audit trail says "Thuis" and never a real person.
* The events area wraps this in the job and subscriber contexts it hands to
  module code (a `ScopedDb` built by the kernel); modules never build one.

## 3. Adding a module

The smallest complete example is `crates/testkit/src/demo.rs` with
`crates/testkit/migrations/demo/9000_demo_notes.sql`.

1. `cargo new --lib modules/<key>` and name the package `thuis-<key>`.
   The root `Cargo.toml` already has `"modules/*"` in `members`; add a
   `thuis-<key> = { path = "modules/<key>" }` line to
   `[workspace.dependencies]`.
2. `[lints] workspace = true`. Use `*.workspace = true` dependencies:
   `thuis-kernel`, `thuis-api`, `sqlx`, `serde`, `utoipa`, `utoipa-axum`,
   `uuid`, `chrono`, `thiserror`, `tracing`. Dev-deps: `thuis-testkit`,
   `tokio`.
3. Implement `thuis_kernel::Module<thuis_api::AppState>`:
   * `key()`: lowercase snake, not in `module::RESERVED_KEYS`. It is the URL
     prefix (`/api/v1/<key>`), the schema name and the permission prefix.
   * `permissions()`: `Permission::new("<key>.<action>", "...")`, usually
     `read`, `write`, plus special ones (`returns.print`).
   * `migrations()`: `Some(ModuleMigrations { range, migrator:
     sqlx::migrate!("./migrations") })` with the module's version range.
     The `./` matters: `migrate!("migrations")` does not compile.
   * `routes()`: `OpenApiRouter::new().routes(routes!(list, create, ...))`.
     Paths are relative to `/api/v1/<key>`. Give every handler an explicit
     `operation_id = "<key>_<entity>_<verb>"` (`returns_cases_list`); the
     registry prefixes any id without `<key>_`, and `thuis openapi` plus a
     test fail on duplicates. The iOS client names its methods after them.
   * `manifest()`: the tab-bar entry (title in `cx.locale`, SF Symbol name,
     order). The registry fills in `key` and hides the entry from people
     without any of the module's permissions.
   * `jobs()` and `subscriptions()` are optional (see below).
   * `console()` is optional: the module's pages in the admin web
     console, under `/admin/<key>` (§13).
   * `shows_in_apps()` is optional (default `true`). A module that only
     offers an API and has no tab (recognize) returns `false`: the registry
     then leaves it out of `GET /api/v1/me` for everyone, whatever their
     permissions. Its `manifest()` must still return an entry.
   * Settings from the environment: the module never reads them itself.
     It takes a config struct in its constructor with a
     `load(&dyn thuis_kernel::config::Source)` function;
     `bins/thuis/src/registry.rs` calls it with `Env` for `thuis serve`
     only (`registry::for_serving`) and builds the module "off" for
     `migrate`, `verify` and `openapi` (`registry::modules`), so a missing
     or bad setting never stops those. Example: `RecognizeConfig`.
4. Add a `build.rs` so a new migration file triggers a rebuild
   (`sqlx::migrate!` only notices files it already embedded):

   ```rust
   #![allow(clippy::print_stdout)] // cargo reads build-script stdout
   fn main() {
       println!("cargo:rerun-if-changed=migrations");
   }
   ```
5. Register it in `bins/thuis/src/registry.rs`, one line, in tab-bar order.
6. Run `scripts/dev-db.sh migrate`, write the queries, then
   `scripts/sqlx-prepare.sh`.
7. Write tests: RLS tests with `TestDb::with_plan`, HTTP tests with
   `TestApp::with_modules(ModuleRegistry::new().register(MyModule)?)`.

`ModuleRegistry::register` rejects bad keys, duplicates, permissions outside
the module's prefix, and version ranges below 3000, overlapping another module,
or holding versions outside the range.

### Background work: `jobs()` and `subscriptions()`

```rust
use thuis_kernel::events::{Event, Subscription};
use thuis_kernel::jobs::{JobContext, JobSpec};

fn jobs(&self) -> Vec<JobSpec> {
    vec![
        // Queued by the module itself (jobs::enqueue) ...
        JobSpec::new("returns.print_label", print_label).max_attempts(3),
        // ... or on a schedule: cron in Europe/Brussels, run as the system identity.
        JobSpec::new("returns.remind_drop_off", remind).schedule("0 9 * * *"),
    ]
}

fn subscriptions(&self) -> Vec<Subscription> {
    vec![Subscription::new("inventory.item.deleted", |cx: JobContext, event: Event| async move {
        let mut tx = cx.db().begin().await?; // as the person who caused the event
        sqlx::query!("UPDATE returns.cases SET item_id = NULL WHERE item_id = $1", event.entity_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    })]
}

async fn print_label(cx: JobContext) -> thuis_kernel::Result<()> {
    let input: LabelJob = cx.payload()?; // a bad payload fails at once, no retries
    // cx.db(): ScopedDb as the person who queued it (re-checked: a disabled
    // person's job fails). cx.attempt(), cx.is_last_attempt(), cx.now().
    // Long work checks cx.is_cancelled() or selects on cx.cancelled().
    Ok(())
}
```

* Job kinds start with `<key>.`; start-up fails otherwise. Handlers run
  **at least once**: make them idempotent (a crash after the work and before
  the bookkeeping runs them again).
* A returned error is retried with backoff (10 s, 20 s, 40 s ... up to 1 h,
  with jitter) until `max_attempts` (default 5), then the job is `failed`
  and the admin can retry it (`POST /api/v1/jobs/{id}/retry`). `Invalid`,
  `Forbidden`, `NotFound` and other errors that cannot improve fail at once.
  A job running longer than its `timeout` (default 10 min) is stopped and
  retried.
* A schedule runs each occurrence once across all processes. After
  downtime, the latest missed occurrence still runs if it is less than
  `catch_up` old (default 6 h). On the day clocks change, a time that does
  not exist (02:30 in March) runs at 03:00; a time that happens twice runs
  once.
* A subscription names an event type (`inventory.item.deleted`) or a prefix
  (`inventory.item.*`). Each matching event becomes one `events.deliver`
  job per subscription (default 10 attempts, `.max_attempts(n)`), running
  as the event's actor (the system identity for kernel events). Name a
  second subscription to the same type with `.named("...")`.

## 4. Migrations

### Version ranges

All sets share one `public._sqlx_migrations` table. Each set runs with
`ignore_missing`, so a set never complains about another set's rows. Ranges
must never overlap.

| Range | Owner | Directory |
|---|---|---|
| 1000-1099 | base schema (foundation; done) | `migrations/kernel/` |
| 1100-1199 | identity | `migrations/kernel/` |
| 1200-1299 | authz | `migrations/kernel/` |
| 1300-1399 | events, jobs, SSE, notifications | `migrations/kernel/` |
| 1400-1499 | files, links, audit, status, settings | `migrations/kernel/` |
| 1500-1599 | printing (1500 used) | `migrations/kernel/` |
| 1600-1999 | kernel, reserved (a test rejects files here) | |
| 2000-2999 | unused: modules start at 3000 | |
| 3000-3999 | inventory module | `modules/inventory/migrations/` |
| 4000-4999 | returns module | `modules/returns/migrations/` |
| 5000+ | next modules, 1000 each | `modules/<key>/migrations/` |
| 9000-9099 | test-only demo module | `crates/testkit/migrations/demo/` |

`crates/kernel/src/migrations.rs` (`ranges`) has a test that every kernel
migration sits in an assigned sub-range. The foundation's base schema is
1000-1004; 1004 (`core_hardening`) holds the security-review fixes described
below.

### Rules

* File name: `<version>_<area>_<what>.sql`, e.g. `1100_identity_oidc.sql`.
  Number versions from the start of your range: 1100, 1101, ...
* **Never edit a migration that has been applied anywhere**: sqlx refuses a
  changed checksum. While iterating on your own new migration, use your own
  copy of the workspace and database (§9) and `scripts/dev-db.sh recreate`.
  Changes to the base tables (1000-1004) are new migrations in your own range
  (`ALTER TABLE core.sessions ...`).
* Out-of-order is fine: a 1105 landing after 1203 was applied is still
  applied. Keep every migration independent of later ranges.
* Migrations run as `thuis_owner` (the runner does `SET ROLE thuis_owner`
  under advisory lock `0x7468_7569_735f_6d67`), so everything they create is
  owned by `thuis_owner`. The app role `thuis_app` gets explicit grants.
* Postgres 18: `uuidv7()` for ids, `timestamptz` everywhere, money as
  `amount_cents bigint` + `currency char(3)`.

### Every table: the checklist

Two tests check the structure:

* `crates/testkit/tests/architecture.rs` (text, early warning): each
  `CREATE [UNLOGGED] TABLE` has `ALTER TABLE ... ENABLE ROW LEVEL SECURITY`
  and `... FORCE ROW LEVEL SECURITY`, and no migration contains `DISABLE` /
  `NO FORCE ROW LEVEL SECURITY`, `SECURITY DEFINER`, `BYPASSRLS`, `TO
  PUBLIC` or a materialized view.
* `crates/db/tests/catalog.rs` (the real thing, on the migrated database):
  every table in our schemas is owned by `thuis_owner`, has RLS enabled and
  forced and at least one policy; there are no views, materialized views,
  foreign tables or SECURITY DEFINER functions; `thuis_app` has no CREATE,
  TRUNCATE, TRIGGER or REFERENCES anywhere and is not a member of
  `thuis_owner`. Add your module's migration set to its plan.

The rest is on review. The template (the demo module follows it):

```sql
CREATE SCHEMA returns;                                  -- module schema = key
GRANT USAGE ON SCHEMA returns TO thuis_app;

CREATE TABLE returns.cases (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id   uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    -- ... columns ...
    label_file uuid,                                    -- a space-scoped reference
    created_by uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    version    integer NOT NULL DEFAULT 1,
    UNIQUE (space_id, id),                              -- target for same-space references
    FOREIGN KEY (space_id, label_file) REFERENCES core.files (space_id, id)
        ON DELETE SET NULL (label_file)
);
CREATE INDEX cases_by_space ON returns.cases (space_id, created_at);
CREATE TRIGGER cases_touch BEFORE UPDATE ON returns.cases
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();   -- updated_at + version
CREATE TRIGGER cases_created_by BEFORE INSERT OR UPDATE ON returns.cases
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();  -- authorship can't be forged

ALTER TABLE returns.cases ENABLE ROW LEVEL SECURITY;
ALTER TABLE returns.cases FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON returns.cases FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON returns.cases FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON returns.cases TO thuis_app;
```

* Kernel tables use `core.is_system()`, `core.is_admin()` and
  `core.current_user_id()` in their policies. Space tables use only
  `core.can_access` / `core.can_manage`. Both return false for a
  soft-deleted space: only the admin still sees or restores its rows.
* **References to space-scoped rows are same-space composite keys**:
  `UNIQUE (space_id, id)` on the target, `FOREIGN KEY (space_id, x_id)
  REFERENCES ... (space_id, id)` on the source. A plain `REFERENCES
  core.files (id)` is checked without RLS, so it would let a row point into
  another space and tell its author whether that id exists. `core.files`
  has `UNIQUE (space_id, id)` for this.
* **Unique indexes on space data include `space_id`** (as
  `core.entity_links_unique` does). A global unique index tells people in
  one space what exists in another (a 409) and lets them squat values.
* **`created_by` gets the `core.stamp_created_by()` trigger**: on insert it
  is the acting person (the admin and system may set it, for imports and
  background work); on update it never changes. `core.settings.updated_by`
  has `core.stamp_updated_by()`.
* **`core.space_members` policies must never call `can_access` or
  `can_manage`**: those read `space_members`, so a call there recurses.
  People see only their own membership rows. Owners manage members through
  kernel code with a `SystemDb`, after a Rust-side `can_manage` check.
* `INSERT ... RETURNING` needs the new row to pass the table's SELECT policy.
  Append-only tables a member may write but not read (`core.audit_log`,
  `core.jobs`) must be inserted **without RETURNING** by non-admins.
* Every `current_setting` call goes through the helpers. A GUC set earlier in
  a session reads back as `''`, not NULL, and the helpers handle that.

## 5. Errors

* Kernel and modules return `thuis_kernel::Result<T>` (`Error`). Build
  errors with the helpers: `Error::forbidden("you need returns.print")`,
  `Error::not_found("return")`, `Error::invalid("name is empty")`,
  `Error::conflict(..)`, `Error::PreconditionFailed(..)`,
  `Error::internal("note for the log")`.
* `?` on a `sqlx::Error` classifies it once in `From<sqlx::Error>`:

  | Database error | Result |
  |---|---|
  | `RowNotFound` | 404 |
  | RLS (42501) | 403 |
  | unique (23505) or foreign key (23503) | 409 |
  | check (23514), not null (23502), bad text (22P02, 22001, 22003, 22007, 22008, 22021) | 422 |
  | pool timeout, serialization failure or deadlock | 503 |
  | anything else (other 22xxx included: those are bugs) | 500, logged, generic text to the client |

  Map a specific constraint yourself when the client deserves a better
  message.
* Handlers return `thuis_api::ApiResult<T>`. `ApiError` renders RFC 9457
  `application/problem+json` like this:

  ```json
  {"type": "/problems/forbidden", "title": "Forbidden", "status": 403,
   "detail": "...", "code": "forbidden"}
  ```

  A refusal people will read in the apps also gets a **reason**:
  `Error::invalid("title must be at most 120 characters").reason("returns.too_long").param("field", "title").param("max", 120)`
  adds `"reason": "returns.too_long", "params": {"field": "title", "max": "120"}`
  to the problem (params are strings). The apps translate the reason into
  nl or en and fall back to `detail`, which stays plain English. Reasons
  are `<module>.<words>`, listed in the module's contract; never change
  one's meaning, add a new one instead. `Error::base()` (or `into_base()`)
  gives the error under a reason when you match on the kind; the status
  and `code` never depend on the reason.

  `code` is the stable field clients switch on. The full list:
  `unauthenticated` 401, `forbidden` 403, `not_found` 404,
  `method_not_allowed` 405 (with `Allow`), `conflict` 409,
  `precondition_failed` 412, `payload_too_large` 413,
  `unsupported_media_type` 415, `invalid` 422, `precondition_required`
  428, `unavailable` 503, `internal` 500. A JSON body without
  `Content-Type: application/json` is a 415 and one over the 2 MB default
  limit a 413; a body that does not parse or match the type is a 422.
  The details of a 5xx are never sent; they are logged with the request id.
* Crate-specific error enums use `thiserror` and convert into `Error`.
* No `unwrap()`, `expect()`, `panic!` or `todo!()` in non-test code
  (clippy denies them). A provably infallible case gets `#[allow]` plus a
  comment saying why.
* Logs go through `tracing` (`tracing::info!(field = %value, "message")`),
  never `println!`. Never log tokens, codes, passwords or full request
  bodies. Paths are logged, so no secrets go in URLs. Authorization and
  Cookie headers are already masked.

## 6. Routes and OpenAPI

* Handlers take extractors in this order: `State` (if needed), `Auth`, `Db`,
  `Path`/`Query`, `IfMatch`, `Json` last. Use the wrappers from
  `thuis_api::extract` (`Json`, `Query`, `Path`), not axum's, so a bad input
  becomes a 422 problem.
* `Auth(actor)` gives an `Arc<Actor>`, cached per request: `user_id()`,
  `is_admin()`, `permissions()`, `session_kind()`. A missing or invalid
  credential is a 401 before your code runs. Bearer comes first; the
  session cookie is the fallback for the web console. It is
  `__Host-thuis_session` (`extract::SESSION_COOKIE`; Secure, `Path=/`, no
  `Domain`, so a sibling subdomain cannot plant or shadow it) and plain
  `thuis_session` only on a local `http://` origin, where browsers refuse
  `__Host-` cookies (`extract::session_cookie_name`). Only the name for the
  current mode is read.
* Each transport carries its own session kinds: the cookie only `web`
  sessions, Bearer only `app` and `agent` sessions. A token on the wrong
  transport is a 401.
* `Auth` (and so `Db`) rejects `agent` sessions with a 403. Agent routes
  (print agent, backup ingest) take `AgentAuth(agent)` instead, which
  accepts nothing else. An agent `Actor` is never admin and holds only its
  session's scopes (`core.sessions.scopes`), limited to
  `thuis_kernel::AGENT_SCOPES` (`printing.agent`, `system.backup_report`)
  and to what its person may do. Check them with
  `agent.require_permission("printing.agent")?`.
* `Db(db)` gives a `ScopedDb` for that actor.
* Every handler gets `#[utoipa::path(...)]` with the method, path relative to
  the router it is mounted on, a `tag` (module key, or `thuis_api::openapi::tags::*`
  for areas), an `operation_id = "<area|key>_<entity>_<verb>"`
  (`identity_sessions_list`, `returns_cases_create`), `security(("bearer" =
  []), ("session_cookie" = []))` unless public, and every response including problems
  (`body = Problem, content_type = "application/problem+json"`).
  Request and response types derive `ToSchema`.
  `cargo run -p thuis -- openapi` prints the document and fails on missing
  or duplicate operation ids, on a `$ref` to nothing and on an unknown
  `x-thuis-audience`; the iOS client is generated from it.
* **Every `$ref` resolves.** utoipa publishes the schemas of request and
  response bodies only. A type used only by `IntoParams` (a query enum
  such as `ReturnsCaseFilter`) gets a `$ref` but no component: publish it
  from the router, `OpenApiRouter::with_openapi(QuerySchemas::openapi())`
  with `#[derive(OpenApi)] #[openapi(components(schemas(..)))] struct
  QuerySchemas;` (see `modules/returns/src/lib.rs`).
  `thuis_api::openapi::unresolved_references` finds them; the `thuis`
  binary's tests and `thuis openapi` refuse them.
* **Operations the apps must not call say who they are for**, with the
  extension `x-thuis-audience` on the operation (`extensions(("x-thuis-audience"
  = json!("agent")))` in `#[utoipa::path]`, after `operation_id`). The
  values (`thuis_api::openapi::audience`):
  `agent` (print agent, `thuis-backup`: agent tokens only), `console` (the
  web console only: the job queue, the audit log, the sign-out form, the
  CSRF token), `browser` (pages of the sign-in flow a browser opens:
  `/auth/login`, `/auth/callback`, invites, login links), `probe`
  (`/healthz`, `/readyz`). An operation without it is for the apps (and
  the console). Operation ids stay as they are; a client generator drops
  every operation with the extension. Admin-only operations the iPhone app
  offers to the admin (people, presets, invites, space restore and purge)
  are app operations and carry no audience. The `thuis` binary's test
  lists every tagged operation, so adding one means saying who it is for.
* JSON is snake_case (serde default for Rust fields). Ids are UUID strings.
  Times are RFC 3339 UTC. Enums are lowercase snake strings.
* Lists use `thuis_kernel::PageQuery` (`?limit=1..200&after=<id>`) and return
  `thuis_kernel::Page<T>` (`{items, next_after}`), ordered by `id`.
  UUIDv7 ids sort by creation time. Fetch `page.fetch_limit()` rows and
  build the page with `Page::from_rows`.
* Lists of space data take `thuis_kernel::scope::ScopeQuery` (`?scope=`).
  Pass `SpaceScope::as_sql(q.scope)` to SQL as
  `WHERE core.space_in_scope(t.space_id, $n)`. The default is shared plus
  your own personal space. `mine` is your personal space only. `shared` is
  shared spaces only. `all` is everything visible, which for the admin is
  every person's space. RLS still decides what is visible.
* Optimistic concurrency: single-row GET sets `ETag` with
  `thuis_api::extract::etag(version)`. PATCH, PUT and DELETE take
  `IfMatch(version)` and run `UPDATE ... WHERE id = $1 AND version = $2`.
  When no row is updated, return 412 if the row still exists and 404
  otherwise; see the example in `extract/precondition.rs`. A missing
  `If-Match` is a 428.
* Deletes are soft: set `deleted_at`, and filter `deleted_at IS NULL` on
  reads. The `system.purge` job (daily, 03:30 Brussels) deletes rows
  soft-deleted more than 30 days ago from every table with a `deleted_at
  timestamptz` column, module tables included, acting as the system
  identity (§2), referencing tables first, with one `system.purged` audit
  row each. A row that is still referenced (`RESTRICT`) is kept. Do not
  give a module table a `deleted_at` you want to keep for longer.
  `core.files` is purged by the files area (with the blobs); a space is
  kept until its files are gone.
* Deleting a space: write its audit row and its `space.deleted` event
  **before** the `UPDATE core.spaces SET deleted_at = now()` in the same
  transaction. Afterwards the space grants nothing, so those inserts would
  be refused. Restoring (`deleted_at = NULL`) is admin only; changing a
  space's `kind`, `owner_id` or `created_by` is admin/system only; hard
  deletes are admin/system only.
* Paths are plural nouns in kebab-case: `/api/v1/returns/cases/{id}`.
  Actions that are not CRUD are POST sub-resources:
  `/cases/{id}/print`.
* Area routers are already mounted (see the AREA MAP). Only add routes
  inside your own area file. `/api/openapi.json`, `/healthz` and `/readyz`
  sit outside `/api/v1`.

## 7. Tests

* **Unit tests** go next to the code (`#[cfg(test)] mod tests`) and need no
  database.
* **Database tests** use `thuis_testkit::TestDb`.
  `TestDb::new().await` gives a fresh database with the kernel migrations.
  `TestDb::with_plan(&plan)` adds modules. Each test gets its own database,
  cloned from a template that is built once per migration fingerprint, so
  tests run in parallel and finish in milliseconds. The database is dropped
  when the `TestDb` drops; set `THUIS_TEST_KEEP_DB=1` to keep it for
  inspection. While the drop waits, it ends sign-ins stuck for 2 s in the
  cluster: a background task of a `TestApp` can be half-way through
  connecting when the test's runtime stops, and Postgres would hold every
  `DROP DATABASE` for a minute (`authentication_timeout`) because of it.
  * Fixtures: `db.user("Alice")`, `db.admin("Walid")` (each with a personal
    space), `db.shared_space("Home")`, `db.add_member(space, user, role,
    expires_at)`, `db.session(user)` (an `app` bearer token),
    `db.session_of_kind(user, SessionKind::Web)` (a cookie token),
    `db.agent_session(user, &["printing.agent"])`,
    `db.grant_permission(user, "returns.read")`, `db.revoke_sessions(user)`.
  * Every database already holds one user, the system identity "Thuis"
    (`acting::SYSTEM_USER_ID`). Count people with `WHERE kind = 'person'`.
  * Act as people with `db.scoped(user_id, is_admin)`. Use
    `db.superuser()` only to arrange data or look behind RLS, never to
    test access.
* **HTTP tests** use `thuis_testkit::TestApp`: the full router and
  middleware, driven with `oneshot`.
  * Build it with `TestApp::new()` or `TestApp::with_modules(registry)`,
    plus `with_modules_and_env(registry, env)` for area settings.
  * Send requests with `app.get(path)`, `app.get_as(path, &token)` (Bearer),
    `app.get_with_cookie(path, &token)`, `app.send(method, path,
    Some(&token), Some(&json))` and `app.request(http::Request)`. The
    response gives `.status`, `.json::<T>()`, `.value()` and `.header(..)`.
  * `app.request_stream(request)` returns the unbuffered `http::Response`
    for streaming bodies (SSE); read it frame by frame with a timeout.
  * `app.clock` is a `FakeClock` behind `AppState::clock()`. Database
    `now()` is real time, so build expiry tests from `Utc::now()`.
* Every module ships at least:
  * an RLS test that a member of another space sees and changes nothing,
    with no WHERE clause;
  * a viewer-cannot-write test;
  * a test that `created_by` cannot be forged and that a reference into
    another space fails (23503) like a missing one;
  * an HTTP test per endpoint for 200 and 401;
  * a 403 test for a missing permission.
* Integration-test files (`tests/*.rs`) start with
  `#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]`.
  Clippy's in-test allowance doesn't cover helper functions there.
* Per-area fixtures go in `crates/testkit/src/areas/<area>.rs` only.
* `crates/db/tests/kernel_policies.rs` covers every kernel table's insert
  and update paths as `thuis_app`; extend it when you change a kernel
  policy. `crates/db/tests/session_context.rs` checks that no context
  survives its transaction (commit, drop, error, cancellation).

## 8. Lint, format, build

```sh
cargo fmt --all                                     # format
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                              # needs the dev database
scripts/sqlx-prepare.sh                             # after changing any query! / migration
scripts/ci.sh                                       # all of the above, as CI runs it
```

* `CARGO_BUILD_JOBS=8` is the default in `.cargo/config.toml`. The machine
  runs other projects too.
* **sqlx: compile-time checked macros.** `query!`, `query_as!` and
  `query_scalar!` are checked against the dev database (`DATABASE_URL` in
  `.cargo/config.toml`). `.sqlx/` holds the offline metadata, so CI and
  Docker builds use `SQLX_OFFLINE=true` with no database.
  * Regenerate with `scripts/sqlx-prepare.sh` and commit the result.
    `--check` only verifies it. `cargo sqlx prepare` deletes `.sqlx/` before
    rebuilding, so run it only when the whole workspace compiles; the
    script restores the old `.sqlx/` if it fails.
  * The macros check online whenever `DATABASE_URL` is set; there is no
    fallback to `.sqlx/`. Your `DATABASE_URL` database must therefore hold
    every migration the code you compile queries.
  * A new migration plus a query on it: run `scripts/dev-db.sh migrate`
    first. It applies migrations with sqlx-cli without building the
    workspace, which avoids a chicken-and-egg problem.
  * Use the runtime API (`sqlx::query(..)`) only for statements the macros
    cannot check: `SET ROLE`, DO blocks, advisory locks, generated
    identifiers wrapped in `AssertSqlSafe`. Also use it for test-only
    schemas.
  * Use `fetch_one` on a `query!` that selects `set_config(...)`. In sqlx
    0.9, a `query!` with output columns has no `.execute()`.
* Column nullability: alias with `AS "name!"` when Postgres cannot prove
  NOT NULL (for example `count(*)`, functions, or the outer side of a
  join).

## 9. Dev database

One container, `thuis-dev-db` (postgres:18), at `127.0.0.1:55433`. The
container never touches ports 5432, 5433 or 54321-54434, which belong to
other projects.

```sh
scripts/dev-db.sh start            # create/start, ensure roles + database, migrate
scripts/dev-db.sh migrate          # apply new migrations (sqlx-cli, no build)
scripts/dev-db.sh status           # container state + applied versions
scripts/dev-db.sh psql -c '...'    # superuser psql into thuis_dev (works without a TTY)
scripts/dev-db.sh psql-app         # psql as thuis_app (RLS applies)
scripts/dev-db.sh recreate         # drop + re-create just this database, migrate
scripts/dev-db.sh reset            # delete container and volume, start fresh (EVERYONE's data)
scripts/dev-db.sh clean-test-dbs   # drop leftover thuis_test_* / thuis_tpl_* (nobody's tests running!)
scripts/dev-db.sh env              # print the env vars for running the server
scripts/dev-db.sh stop
```

Roles:

* `thuis_owner` owns every object. `thuis_app` owns nothing and has no
  BYPASSRLS.
* Production roles come from `deploy/postgres/initdb/01-roles.sql`
  (NOLOGIN, idempotent) and `02-database.sh` (LOGIN passwords, database).
* Dev and test run the same SQL. Dev passwords are `thuis_owner_dev` and
  `thuis_app_dev`.
* `reset` refuses to delete a container it did not create (label
  `org.thuis.dev-db`). `reset`, `clean-test-dbs` and `recreate` of the
  default `thuis_dev` affect everyone using the container.
* Without docker exec (CI, another server): `scripts/db-bootstrap.sh` does
  the same against any superuser given in `PGHOST`/`PGPORT`/`PGUSER`/
  `PGPASSWORD` (needs `psql` and sqlx-cli 0.9.1) and prints the env vars.

**Working in parallel.** A private database is not enough. All kernel areas
compile into the same crates, the `query!` macros check online against
`DATABASE_URL` (no fallback to `.sqlx/`), every test template embeds every
file in `migrations/kernel/`, and `cargo sqlx prepare` rewrites the shared
`.sqlx/`. One agent's half-written Rust or migration in a shared tree breaks
everyone's build and tests. So:

1. Each agent works in its **own copy of `backend/`** (its own directory,
   `CARGO_TARGET_DIR` and database), or in a git worktree if the repo owner
   allows it:

   ```sh
   export THUIS_DEV_DB_NAME=thuis_dev_identity
   scripts/dev-db.sh start            # creates and migrates that database
   export DATABASE_URL=postgres://postgres:postgres@127.0.0.1:55433/thuis_dev_identity
   export CARGO_TARGET_DIR=$PWD/target
   ```

   An exported `DATABASE_URL` overrides `.cargo/config.toml`. Tests make
   their own databases (template per migration fingerprint), so they
   isolate themselves once the trees are separate.
2. Integrate area by area into the main tree: the AREA MAP files are
   disjoint, so copying back is mechanical apart from the shared files
   (§11). After each area, run `scripts/dev-db.sh migrate`,
   `scripts/sqlx-prepare.sh` and `scripts/ci.sh` once.

## 10. Running the server locally

```sh
scripts/dev-db.sh start
eval "$(scripts/dev-db.sh env)"
cargo run -p thuis -- admin create-user --name "Walid" --admin
cargo run -p thuis -- serve      # migrates first (THUIS_MIGRATION_DATABASE_URL is set)
cargo run -p thuis -- verify     # migrations, row counts, the API role check
```

* `serve` checks the `THUIS_DATABASE_URL` role before serving and refuses a
  superuser, BYPASSRLS role, member of `thuis_owner` or object owner
  (`refusing to serve: ...`). Every pooled connection is checked again.
* `serve` drops the owner URL after migrating, but it stays in the process
  environment. In production, run `thuis migrate` as a one-shot container
  with `THUIS_MIGRATION_DATABASE_URL`, and start `serve` without it.
* Every variable is validated at start-up, `THUIS_LOG` included: a bad value
  stops the binary with the variable's name.

| Variable | Required | Meaning |
|---|---|---|
| `THUIS_DATABASE_URL` | yes | `thuis_app` connection |
| `THUIS_MIGRATION_DATABASE_URL` | for migrate | `thuis_owner` (or superuser) connection |
| `THUIS_PUBLIC_ORIGIN` | yes | `https://thuis.example`, origin only |
| `THUIS_FILES_DIR` | yes | absolute directory for stored files |
| `THUIS_BIND` | no (`127.0.0.1:8080`) | listen address (`0.0.0.0:8080` in Docker) |
| `THUIS_DB_MAX_CONNECTIONS` | no (10) | pool size, 1-100 |
| `THUIS_MASTER_KEY_FILE` | no | absolute path of the encryption key file |
| `THUIS_FILES_MAX_MB` | no (50) | largest accepted upload, in MiB, 1-1024 |
| `THUIS_LOG` | no (`info,sqlx::postgres::notice=warn`) | tracing filter (invalid = start-up error) |
| `THUIS_LOG_FORMAT` | no (`json`) | `json` or `pretty` |
| `THUIS_JOB_WORKERS` | no (2) | job workers in this process, 0-32 (0: runs no jobs) |
| `THUIS_SSE_MAX_STREAMS_PER_PERSON` | no (5) | open event streams per person, 1-100; a new one closes their oldest |
| `THUIS_SSE_REFRESH_SECONDS` | no (30) | how often an open stream re-reads its person's spaces, 1-30 |
| `THUIS_APNS_KEY_FILE` | for push | absolute path of the Apple push key (`.p8`) |
| `THUIS_APNS_KEY_ID` | for push | its 10-character key id |
| `THUIS_APNS_TEAM_ID` | for push | the 10-character Apple team id |
| `THUIS_APNS_TOPIC` | for push | the app's bundle id |
| `THUIS_PDFIUM_LIBRARY` | no (`/usr/local/lib/libpdfium.so`, where the image has it) | absolute path of `libpdfium.so` for PDF return labels (`scripts/fetch-pdfium.sh` prints one for development); read by `registry::label_renderer` for `thuis serve` only (relative = start-up error); a missing library only makes label PDFs answer 503, and the system check `render.pdfium` says why |
| `THUIS_ANTHROPIC_API_KEY_FILE` | no (unset: photo suggestions off) | absolute path of the Anthropic API key file (empty file: off); `thuis serve` only |
| `THUIS_RECOGNIZE_MODEL` | no (`claude-haiku-5-5`) | the model photo suggestions ask |
| `THUIS_ANTHROPIC_BASE_URL` | no (`https://api.anthropic.com`) | the Messages API; `https` except loopback (tests) |

The four `THUIS_APNS_*` go together: none (no push; notifications are only
listed in the app) or all (a partial set is a start-up error).

Areas load their own settings from `boot.env` in their start hook
(`XConfig::load(boot.env)`), so `kernel/src/config.rs` does not become a
shared edit point. Document new variables in your area's module docs.

## 11. AREA MAP

**Phase 1 is done**: the six areas below were built in parallel and merged
(identity, authz, events, platform, printing, ops), and every
`TODO(integration)` but one (module settings) is wired (see "Integrated
contracts" below). **Phases 2 and 3 are merged too**: the render crate and
the inventory, recognize and returns modules (contracts in
`docs/contracts/`), with their integration wired (the label renderer in
`bins/thuis/src/registry.rs`, its start-up check). The table still says
who owns which files; keep to the "shared" rules when you change another
area's code.

| Area | Kernel code | HTTP (mounted under `/api/v1`) | Migrations | Test fixtures | Tag |
|---|---|---|---|---|---|
| **identity**: invites (QR, 15 min, single use), sessions (list, revoke, sign-out), OIDC sign-in with Pocket ID (start, callback, code-for-session), admin login link, agent pairing | `crates/kernel/src/identity/` (`token.rs` and `session.rs` exist: create with scopes, authenticate) | `crates/api/src/areas/identity.rs`: `/auth`, `/sessions`, `/invites`; also owns `crates/api/src/extract/auth.rs` (cookie handling, CSRF, `AgentAuth`) | 1100-1199 | `crates/testkit/src/areas/identity.rs` | `identity` |
| **authz**: permission sync (registry → `core.permissions` in the start hook), presets (Partner, Kid, House-sitter), grants, spaces and membership APIs (owner manages members), people admin API | `crates/kernel/src/authz/`, `crates/kernel/src/people.rs`, `access.rs` (add, don't break `decide`) | `crates/api/src/areas/authz.rs`: `/people`, `/permissions`, `/presets`, `/spaces` | 1200-1299 | `crates/testkit/src/areas/authz.rs` | `authz` |
| **events + jobs + SSE + notifications**: outbox writer and dispatcher (`core.events`), LISTEN/NOTIFY, job queue and workers (`core.jobs`, `SKIP LOCKED`, retries, unique keys), SSE stream, notifications, soft-delete purge job | `crates/kernel/src/events/`, `jobs/`, `notifications/` (owns `JobSpec` and `Subscription` used by the `Module` trait; both `#[non_exhaustive]`, extend freely) | `crates/api/src/areas/events.rs`: `/events` (SSE), `/notifications` | 1300-1399 | `crates/testkit/src/areas/events.rs` | `events` |
| **files + links + audit + status**: file storage (content-addressed under `THUIS_FILES_DIR`, upload/download, `core.files`), entity links, audit log writer, system status, backup-status ingest from thuis-backup, settings, secrets at rest (XChaCha20 helper, `THUIS_MASTER_KEY_FILE`) | `crates/kernel/src/files/`, `links/`, `audit/`, `status/`, `settings/`, `secrets/` | `crates/api/src/areas/platform.rs` and `platform/`: `/files`, `/links`, `/audit`, `/system`, `/settings` | 1400-1499 | `crates/testkit/src/areas/platform.rs` | `platform` |
| **printing**: label printer (Zebra GK420d, 4×6): print jobs (idempotent, 2-minute expiry), image → 1-bit ZPL, test label, printer status, the agent API (SSE stream, claim, result, heartbeat), the print agent binary | `crates/kernel/src/printing/` | `crates/api/src/areas/printing.rs`: `/printing`; `bins/thuis-print-agent/`, `deploy/print-agent/` | 1500-1599 | `crates/testkit/src/areas/printing.rs` | `printing` |
| **inventory** (a module, `modules/inventory`, package `thuis-inventory`): places, containers, items, photos, tags, QR labels, search, the app's read-cache sync, cross-space moves, the imports of today's data (app bundle, household SQLite, phone backup) | none (module code in `modules/inventory/src/`; `thuis admin inventory ...` in `cli.rs`) | `/api/v1/inventory/*` (`modules/inventory/src/{places,containers,items,photos,tags,qr,search,sync,import}`) | 3000-3999 (`modules/inventory/migrations/`) | `modules/inventory/tests/common/mod.rs`, fixtures in `modules/inventory/tests/fixtures/` | `inventory` |
| **recognize** (module): a photo of an item in, a suggested name, category and tags out, through the Anthropic Messages API (the port of the Vercel function in `server/`); no tables, no jobs, no tab (`shows_in_apps` false) | none: `modules/recognize/` | `modules/recognize/src/routes.rs`: `/recognize` (POST), `/recognize/status` | none | `modules/recognize/tests/common/` (a local Messages API on an ephemeral port) | `recognize` |
| **ops**: Dockerfiles, thuis-backup image (pg_dump 18, off-site to R2, weekly restore test running `thuis verify`), TrueNAS compose, CI | `deploy/` (`docker/`, `backup/`, `truenas/`, `postgres/`, `ci/`, `local/`, `README.md`), `scripts/ci.sh`, `scripts/db-bootstrap.sh`, `bins/thuis/src/healthcheck.rs` | none | none | none | none |
| **render** (a crate, not a kernel area): return labels (PDF, PNG, JPEG) to the printer's 812 x 1218 one-bit dots; inspection (pages, sizes, text), page previews, crop suggestions, shop/order/tracking guesses, template signatures; pdfium in a sandboxed child process per operation | `crates/render/` (package `thuis-render`, depends on no Thuis crate; contract `docs/contracts/render.md`), the hidden `thuis render-worker` subcommand in `bins/thuis/src/main.rs`, `scripts/fetch-pdfium.sh`, the `pdfium` stage of `deploy/docker/Dockerfile` | none (returns serves it) | none | `FakeRenderer` (feature `testing`); PDF fixtures in `crates/render/tests/support/` | none |
| **returns** (module `thuis-returns`): return parcels from label to refund: cases and their state machine, label import (PDF/PNG/JPEG into core files, crop, templates), printing through the kernel, drop-off receipts, refunds, shops, the money-waiting summary, 09:00 reminders | none (module crate `modules/returns/`, contract `docs/contracts/returns.md`) | `modules/returns/src/*.rs`: `/returns` (33 operations) | 4000-4999 (`modules/returns/migrations/`) | `modules/returns/tests/api/common.rs` (the `Household`) | `returns` |

Shared files and how to touch them:

| File | Rule |
|---|---|
| `Cargo.toml` (root) `[workspace.dependencies]` | Add a line, keep it sorted, and never change another area's dependency version without asking. Adding a feature to an existing line is fine (additive only). `axum/multipart` and `tokio/fs,io-util` are already on. |
| `Cargo.lock` | Changes with any dependency edit; on a conflict, take either side and run `cargo build` to regenerate. |
| `crates/*/Cargo.toml` | Add the dependencies your area needs. |
| `bins/thuis/src/admin.rs` | One `AdminCommand` variant and one match arm per area command (identity: `login-link`, `invite`, `agent-token`, `app-session`; inventory: `inventory ...`). Put the logic in your area's kernel or module code. |
| `bins/thuis/src/registry.rs` | One `.register(..)` line per module in `build`, in tab-bar order (inventory, returns, recognize). Settings from the environment only in `serving_from` (`thuis serve`); `modules()` reads none. The label renderer is built here (`label_renderer`) and handed to `serve` for its start-up check (`render_check.rs`). |
| `crates/testkit/src/app.rs` | Add helpers; don't change existing signatures. `request_stream` exists for SSE. |
| `crates/kernel/src/module.rs` | The events area may change the derives on `JobSpec`, `Subscription` and `ModuleInfo` when it adds handlers. The recognize module added `Module::shows_in_apps` (default `true`). Nothing else. |
| `crates/kernel/src/boot.rs` | Already calls every area's `start` hook in order (printing's last). Don't reorder. |
| `crates/api/src/router.rs` | Already merges every area router (identity, authz, events, platform, printing), and identity's browser routes (`/auth/*`, `/invite/*`) at the root. No edit needed. |
| `crates/api/src/openapi.rs` | Add your schemas via `#[utoipa::path]` and `ToSchema` (collected automatically). Add a tag only for a new area. |
| `crates/kernel/src/error.rs`, `crates/api/src/error.rs` | Add a variant only if no existing one fits, and add it to both. 405, 413 and 415 exist. |
| `migrations/kernel/` | Only files inside your range. |
| `.sqlx/` | Regenerate with `scripts/sqlx-prepare.sh`. Each query is its own file, so parallel additions merge cleanly. |
| `crates/api/src/console/strings.rs` | Every word of the admin console. Add fields; keep each word in one place so a Dutch table can follow. |
| `CONVENTIONS.md` | Add to your area's notes. Change shared rules only with care. |

### Integrated contracts

How the areas call each other since the merge (details in each area's
notes below):

| Contract | Owner | Used by |
|---|---|---|
| Audit rows: `audit::record` (person), `audit::record_system` (system, `.actor(id)` for the person who caused it), `audit::record_in` (either) | platform | identity, authz, printing, files, links, settings, status; the purge job writes its bulk rows in the same shape |
| Events: `events::emit(&mut tx, &NewEvent ..)`, `.by(id)` in system context | events | authz (spaces, members, `person.deactivated`, `person.admin_granted`, `person.admin_revoked`), identity (`identity.session_revoked`), printing (`printing.job_updated`, so job updates reach the SSE stream) |
| Notifications: `notifications::notify` / `notify_admins` | events | identity (`identity.person_joined` to the other admins), status (backup and storage alerts), printing (job results) |
| Push devices: `session::push_targets`, `session::forget_push_token`, `ApnsEnvironment` | identity | the APNs delivery worker (`notifications/deliver.rs`) |
| Access checks: `authz::require` | authz | files, links, settings, printing (the old `files/access.rs` helper is gone) |
| Effective permissions: `core.effective_permissions(person)` | authz | `session::authenticate` (the `Actor`) |
| Kernel permission lists: `KERNEL_PERMISSION_LISTS` | authz | printing, status, events, jobs, notifications |
| Access events re-check SSE access at once: `ACCESS_EVENT_PREFIXES`, `ACCESS_ENTITIES` | events | authz's `space.*` and `person.*`, identity's `identity.session_revoked` |
| Soft-deleted spaces: purge removes rows after 30 days; file GC hard-deletes the files of spaces deleted that long ago, then their blobs | events, platform | authz (`DELETE /spaces/{id}`) |
| Shutdown: `thuis serve` cancels `BackgroundTasks` when the signal arrives, so SSE streams (people's and the print agent's) end before axum waits for connections | kernel | events, printing |
| Label renderer: `Arc<dyn thuis_render::Renderer>` into `ReturnsModule::new`; production `PdfiumRenderer` from `registry::label_renderer` (`THUIS_PDFIUM_LIBRARY`), worker `thuis render-worker` (`main.rs`, before any runtime) | render | returns |
| Start-up check `render.pdfium`: `serve` runs `PdfiumRenderer::self_check` once in the background and records it with `status::record` (no alert); a missing library never stops the server | bins/thuis (`render_check.rs`) | the System page, `GET /api/v1/system/status` |
| Printing a label: `printing::submit(.. Source::Image(label.png()) ..)` (it checks `printing.print`); job results through the `printing.job_updated` subscription (`print_status`) | printing | returns |
| Files: `FileStore` and `core.files` for photos (inventory) and labels, renders and receipts (returns); receipts are `core.entity_links` rows (`returns.case` → `core.file`, relation `receipt`) | platform | inventory, returns |
| `Module::shows_in_apps`: false keeps an API-only module out of `GET /api/v1/me` | kernel (module.rs) | recognize |
| Permission `inventory.write` (declared by inventory) | inventory | recognize (no permission of its own) |

Left open: module settings. `settings::SOURCES` lists the kernel's
settings; a module crate cannot be added to a kernel `const`, so the first
module with settings adds a `Module::settings()` hook
(`TODO(integration)` in `crates/kernel/src/settings/mod.rs`).

Area notes the foundation already depends on:

* **identity** (built; module docs in `crates/kernel/src/identity/mod.rs`)
  * **Secrets.** Every token is 32 random bytes, base64url, with a prefix
    (`thuis_s_` session, `thuis_i_` invite, `thuis_l_` login link,
    `thuis_a_` app code, `thuis_x_` CSRF). Only `sha256(token)` is stored.
    Codes in paths (`/invite/<code>`, `/auth/link/<code>`) are masked in
    the request log (`extract::loggable_path`).
  * **Sessions.** `session::authenticate` (SystemDb) loads the `Actor`
    (permissions = `core.effective_permissions`, see authz; active users
    only; not revoked or expired) and, at most once a minute, bumps `last_seen_at` and slides
    `expires_at`. `session::authenticate_quietly` checks the same way but
    changes nothing: for requests no person made (the console's
    self-refreshing regions), so they never keep a session alive. Lifetimes (`session::Lifetime`): app 90 days after last
    use; web 12 hours after last use and 7 days after sign-in at most
    (`max_expires_at`; the cookie's `Max-Age` is 7 days); agent until
    revoked. `session::create` (fixed `expires_at`) still exists for
    fixtures.
  * A trigger keeps a revoked session revoked and lets people change only
    `device_name`, `platform`, `apns_token`, `apns_environment`,
    `last_seen_at` and (once) `revoked_at` of their own sessions; owner,
    kind, token, scopes and lifetime change only in system context.
  * **Sign-in** (Pocket ID, OIDC code flow with PKCE S256, `state`,
    `nonce`, and a browser-binding cookie `__Host-thuis_auth_<tag>`,
    `Path=/`; on a local `http://` origin `thuis_auth_<tag>` scoped to
    `/auth/callback`): web `GET /auth/login?return_to=/path` → Pocket ID →
    `GET /auth/callback` → `__Host-thuis_session` cookie (HttpOnly,
    SameSite=Lax, Path=/, Secure; `thuis_session`, not Secure, when the
    origin is `http://localhost`/loopback) →
    `return_to` (local paths only, `redirect::safe_return_to`). App
    (ASWebAuthenticationSession): `GET /auth/login?client=app&redirect_uri=
    thuis://auth/callback&code_challenge=<S256>&state=<s>` → … →
    `thuis://auth/callback?code=<60 s, one use>&state=<s>` (or `error=`
    `not_invited`, `invite_invalid`, `account_disabled`, `account_in_use`,
    `wrong_account`, `access_denied`, `expired`, `sign_in_failed`,
    `temporarily_unavailable`) → `POST /api/v1/auth/token {code,
    code_verifier, device_name, platform}` → `{token, session_id,
    expires_at, user, passkey_setup_url}`. ID tokens: RS/PS/ES256/ES384/
    EdDSA only, `iss`, `aud` (and `azp`), `exp`, `iat`, nonce; JWKS cached
    an hour and refetched on an unknown `kid` (at most every 30 s). People
    are matched by `core.users.oidc_sub`; an unknown subject is refused
    unless the sign-in carries an invite.
  * **Invites** (`core.invites`, `purpose = 'invite'`, 15 minutes, one
    use): `POST /api/v1/invites` (admin) either `{display_name, locale,
    preset_id, spaces: [{space_id, role, expires_at}]}` (creates the
    person now with status `invited`) or `{user_id}` (links an existing
    person; replaces their open invites). Returns `url`
    (`<origin>/invite/<code>`) and `qr_svg_url`. `GET /invite/<code>`
    starts the sign-in carrying the invite; the callback consumes it
    atomically (`UPDATE … WHERE used_at IS NULL … RETURNING`), binds the
    OIDC subject, sets `active`, notifies the admins
    (`identity.person_joined`). QR images come from codes kept in memory
    (the database has only hashes): after a restart, or for an invite made
    on the command line, `qr.svg` is 404; make a new invite.
    `invites::list_open` leaves out invites of people who are deactivated,
    and deactivating a person revokes their open invites in the same
    transaction (`authz::people::deactivate`). `invites::get` finds one
    invite, open or not (`FoundInvite { info, open }`), for pages that
    explain an invite that ended.
  * **Pocket ID admin API** (optional, `THUIS_POCKET_ID_URL` +
    `THUIS_POCKET_ID_API_KEY_FILE`, key with `users:write` and
    `users:login-codes`): opening a newcomer's invite creates their Pocket
    ID account (once per invite) and a one-time code, sends them to
    `<issuer>/lc/<code>?redirect=<authorize URL>`, and after sign-in to
    `<issuer>/settings/account` to add a passkey (the app gets it as
    `passkey_setup_url`; every signed-in person finds the same page as
    `account_url` on `GET /api/v1/me` whenever OIDC is configured, `null`
    otherwise: `Identity::account_url`). The account must be the one that signs in
    (`wrong_account` otherwise). **The first browser to get a code owns
    the invite**: in a browser, `GET /invite/<code>` for such an invite
    only shows a Continue page (a link preview makes nothing), and its
    button (`POST /invite/<code>`, same-origin only) makes the account and
    the code; the app (`client=app`) skips the page. The first code binds
    the invite to that browser (`core.invites.login_code_browser_hash`,
    migration 1101, set once) with a `__Host-thuis_invite_<tag>` cookie
    (`Path=/`; `thuis_invite_<tag>` on `/invite` locally) that lives as
    long as the invite. That browser may continue again (a fresh code);
    any other (a leaked or forwarded link) gets a 409 page "opened on
    another device" and no code, so a leaked link cannot sign anyone into
    the newcomer's Pocket ID account and add their own passkey. The admin
    makes a new invite if the newcomer really changed devices. **Without the API** (manual step): the
    admin creates the person's account in Pocket ID and gives them a
    Pocket ID login code to register a passkey; then they scan the Thuis
    invite and sign in with that account.
  * **Bootstrap.** Path 1: `thuis admin create-user --name Walid --admin`,
    then `thuis admin invite --user <id>` (prints link + terminal QR); open
    it on the iPhone (camera or app), sign in with Pocket ID: bound. Path 2
    (lost passkey): `thuis admin login-link [--user <id>]` prints a
    15-minute one-time link; its page has one Sign in button (a POST from
    our origin, so link previews do not use it up) that opens a console
    session.
  * **Agents.** `thuis admin agent-token --name "Print agent" --scope
    printing.agent [--user <id>]` (kernel: `agents::create`) prints the
    token once. It is an `agent` session of the household admin by
    default (scopes must be agent scopes the owner holds; the admin holds
    all), listed under `GET /api/v1/sessions`, revoked with `DELETE
    /api/v1/sessions/{id}`.
  * **App sessions from the command line** (development, a simulator, an
    app test against a real server): `thuis admin app-session --user <id>
    [--device-name <name>]` (kernel: `app_sessions::mint`) makes the
    session `POST /api/v1/auth/token` makes after sign-in
    (`session::create_app`: kind `app`, no scopes, 90 days after its last
    use) for an active person, whether or not they are linked to Pocket
    ID, and prints only the token on stdout (the session id and how to
    revoke it go to stderr), so `TOKEN=$(thuis admin app-session --user
    <id>)` works. The device name is cleaned as the app's is (80
    characters); the platform stays empty. Refused: a deactivated person
    (403), someone who has not accepted their invite and the system
    identity (422), an unknown id (404). Audited as
    `identity.app_session.created` by the system identity (`details:
    {user_id, device_name, via: "command_line"}`, never the token); listed
    and revoked like any session.
  * **CSRF** (cookie sessions; enforced in `Auth`/`Db`, nothing to do in
    handlers): an unsafe method with the cookie needs `Origin` =
    `THUIS_PUBLIC_ORIGIN` (or, without `Origin`, a `Referer` on it) and
    `X-CSRF-Token` = `GET /api/v1/auth/csrf` → `csrf_token`. A plain HTML
    form posts `_csrf` and its handler takes `extract::CsrfForm<T>`
    (actor + `ScopedDb` + form) instead of `Auth`/`Db`/`Form`. Bearer
    requests are exempt. Never read the session cookie yourself.
  * **Sessions API**: `GET /api/v1/sessions[?user_id=]` (own; anyone's for
    the admin; `current` marks this one), `DELETE /api/v1/sessions/{id}`
    (own or admin; 204 also when already revoked; audited),
    `POST /api/v1/auth/logout` (ends this session, clears the cookie),
    `POST /auth/logout` (form). No `If-Match` on these deletes: sessions
    and invites have no version, and revoking twice is harmless.
  * **Push tokens** (events area): the app sends `PUT
    /api/v1/sessions/current/push {apns_token, environment}` (app sessions
    only; `null` stops). Read them with `session::push_targets(&mut
    SystemTx, user_id)` → `[PushTarget {session_id, apns_token,
    environment}]`; call `session::forget_push_token(tx, token)` when APNs
    answers `Unregistered`/`BadDeviceToken`. Sign-out and revoke clear the
    token.
  * **Rate limit**: the public sign-in routes (`/auth/login`,
    `/auth/callback`, `/invite/*`, `/auth/link/*`, `POST
    /api/v1/auth/token`) share a per-client token bucket (default burst
    30, 30/minute). The client is the TCP peer (`serve` passes
    `ConnectInfo`), or `CF-Connecting-IP` (else the first
    `X-Forwarded-For`) only when the peer is a trusted proxy
    (`THUIS_TRUSTED_PROXIES`: `private` by default, which covers
    cloudflared on the Docker network; `none`; or a list of addresses and
    CIDRs). IPv6 clients count per /64, so one host cannot rotate through
    its addresses. The table holds at most 10 000 clients; when full it
    drops refilled buckets, then the fullest one, never a blocked client's.
    429 is an HTML page (browser routes) or a `too_many_requests` problem
    (JSON), with `Retry-After`.
  * **Audit actions**: `identity.invite.created`, `.invite.revoked`,
    `.invite.redeemed`, `.session.revoked`, `.agent_token.created`,
    `.app_session.created`, `.login_link.created`, `.login_link.used`
    (command-line actions name
    the system identity with `details.via = "command_line"`).
  * **Settings** (loaded in the start hook from `boot.env`):

    | Variable | Default | Meaning |
    |---|---|---|
    | `THUIS_OIDC_ISSUER` | unset = sign-in off (503 page; login links still work) | `https://auth.wystudio.be` (https, or http on loopback) |
    | `THUIS_OIDC_CLIENT_ID` | with the issuer | the OIDC client in Pocket ID |
    | `THUIS_OIDC_CLIENT_SECRET_FILE` | with the issuer | file holding its secret |
    | `THUIS_OIDC_INTERNAL_URL` | the issuer | where the server fetches discovery (e.g. `http://pocket-id:1411`); the issuer must still match |
    | `THUIS_OIDC_APP_REDIRECT_URIS` | `thuis://auth/callback` | comma-separated, exact match |
    | `THUIS_POCKET_ID_URL` | unset = no account creation | Pocket ID base URL for its admin API |
    | `THUIS_POCKET_ID_API_KEY_FILE` | with the URL | file holding the API key |
    | `THUIS_AUTH_RATE_BURST` | 30 | sign-in requests per address at once |
    | `THUIS_AUTH_RATE_PER_MINUTE` | 30 | refill per minute |
    | `THUIS_TRUSTED_PROXIES` | `private` | peers whose `CF-Connecting-IP`/`X-Forwarded-For` is believed: `private`, `none`, or `10.0.0.0/8,fd00::/8,...` |

    In Pocket ID, register the client with callback URL
    `<THUIS_PUBLIC_ORIGIN>/auth/callback`, PKCE on, not public. The image
    needs `ca-certificates` (TLS roots come from the system).
  * Tests: `thuis_testkit::areas::identity::{MockOidc, Browser, Tweaks,
    pkce_pair, app_login_query}` run the real flows against a local mock
    provider (`TestApp::with_modules_and_env(registry, oidc.env())`);
    `TestDb::bind_subject`, `TestDb::set_status`.
* **authz**
  * **Checking access in a module.** Inside the `ScopedTx` that does the
    work, call `thuis_kernel::authz::require(&mut tx, &actor,
    Some("returns.write"), space_id, Access::Write).await?` (`None` when
    only a space role matters). It reads the caller's current role (an
    unexpired membership of a live space) and applies `access::decide`.
    The `Decision` it returns is `Allowed` or `AllowedViaAdmin`; pass
    `decision.via_admin()` to the audit row. A denial is a 403 with a
    reason you may show. RLS (`core.can_access`) checks the role again on
    every row, so `require` is about clear errors and the permission
    half, not a replacement for policies.
  * **Kernel-area permissions** (contract 8): keep a `pub const
    PERMISSIONS: &[Permission]` in your kernel directory and list it in
    `KERNEL_PERMISSION_LISTS` in `crates/kernel/src/authz/mod.rs` (today:
    `printing`, `status`, `events`, `jobs`, `notifications`). The start
    hook then registers it with the modules' permissions and
    `AGENT_SCOPES`; `authz::kernel_permissions()` returns them.
  * **Permission sync.** `authz::start` upserts every declared key into
    `core.permissions` (module, description) under an advisory lock, and
    sets `retired_at` on keys nobody declares any more. It never deletes:
    grants and preset entries of a switched-off module survive and work
    again when it comes back.
  * **Effective permissions.** `core.effective_permissions(person)`
    (migration 1200) = (preset keys ∪ extra grants) ∩ registered,
    unretired keys. Presets store plain key strings, so a preset may name
    a key before its module exists; it is ignored until it is declared.
    `session::authenticate` loads `Actor.permissions` from this function,
    so `GET /me` and every check see the same list.
  * **Presets** Partner, Kid and House-sitter are seeded by migration
    1200. The admin edits them (`PUT /presets/{id}` with `If-Match`); a
    change counts from the holder's next request (the `Actor` is loaded
    per request).
  * **People console** (`/people`, admin only): list (`kind = 'person'`,
    paged), add (through `people::create_user`, so a personal space comes
    with it), edit name/locale/preset (`If-Match`), deactivate (status
    `disabled`, every session and open invite revoked, same transaction) and reactivate
    (old sessions stay revoked), extra grants (`PUT`/`DELETE
    /people/{id}/permissions/{key}`; only registered, unretired keys),
    the admin flag (`PUT`/`DELETE /people/{id}/admin`), effective
    permissions. Deactivating and the admin flag emit `person.deactivated`,
    `person.admin_granted` and `person.admin_revoked` (no space, so only
    the admin's screens get them), which make every open stream re-check
    its access at once.
  * **The household keeps an active admin.** Demoting or deactivating
    the last one is a 409. The Rust check locks the active admins' rows
    first (so two admins cannot demote each other at once); a trigger on
    `core.users` refuses it too (23514, 422) for person contexts. System
    context and fixtures are exempt.
  * **Spaces.** Shared spaces are created by the admin, who becomes the
    first owner. Owners rename and soft-delete (`If-Match`); restore and
    purge (`POST /spaces/{id}/restore`, `/purge`, only a soft-deleted
    space) are the admin's. The audit row and event are written before the
    soft delete. A purge cascades to the space's events and sets the audit
    rows' `space_id` to null (`entity_id` keeps the id), so its own event
    has no space (it fans out to everyone). File blobs are left for
    platform GC.
    `GET /spaces?scope=mine|shared|all` uses `core.space_in_scope`;
    `include_deleted=true` is admin only.
  * **Personal spaces** belong to their person alone: no other members
    (adding, changing, removing or leaving is a 409), never soft-deleted
    or purged. Renaming is fine. Enforced in the kernel, not by a trigger.
  * **Members.** `core.space_members` writes are system/admin only by
    policy. `authz::members` reads the caller's right through their own
    RLS, then writes with `SystemDb` in one transaction that locks the
    space row (`FOR UPDATE`) and decides again. Use it rather than writing
    memberships yourself. `space_members.version` (migration 1200) backs
    `If-Match` on `PATCH /spaces/{id}/members/{user_id}`. A member with an
    `expires_at` in the past is listed (`expired: true`) but has no access;
    renewing them restores it.
  * **A shared space keeps an owner without an end date.** Demoting,
    expiring, removing or leaving as the last such owner is a 409, for the
    admin too.
  * **Audit and events.** Every change writes `core.audit_log` and (for
    spaces and members) `core.events` in its own transaction through
    `authz/record.rs`, which calls `audit::record_in` (person or system
    transaction, with the acting person as `actor`) and `events::emit`
    (`.by(actor)`). Event types: `space.created`, `space.renamed`,
    `space.deleted`, `space.restored`, `space.purged`,
    `space.member_added`, `space.member_changed`, `space.member_removed`,
    `space.member_left`.
  * **Test fixtures** (`crates/testkit/src/areas/authz.rs`, on `TestDb`):
    `preset(name)`, `set_preset(user, Some(id))`,
    `set_preset_permissions(id, &[..])`, `deactivate(user)`,
    `set_admin(user, bool)`, `sync_permissions(&registry.info())`. HTTP
    matrices for every endpoint are in `crates/api/tests/authz.rs`.
* **events**
  * Emit an event in the same transaction as the change, so it exists only
    if the change commits: `events::emit(&mut tx, &NewEvent::new(
    "returns.case.dropped_off").in_space(space).about("returns.case", id)
    .payload(json!({ "status": "dropped_off" })))`. Types are
    `<module>.<entity>.<what happened>`; payloads are small (8 KiB) and
    never hold secrets. A person may emit into spaces they can write, as
    themselves. An event without a space reaches only the admin, unless it
    is addressed to one person with `.for_person(id)` (the admin may
    address anyone; people only themselves). In system context, name the
    person who acted with `.by(user_id)` (otherwise `actor_id` is the
    session's person, or null for the system). Use `emit` rather than an
    `INSERT INTO core.events` of your own; it checks the type and payload
    size.
  * Open screens get events over `GET /api/v1/events` (SSE) after the
    dispatcher marked them, filtered per person by the same rules as the
    read policy (an equivalence test keeps them in step). Access is re-read
    every 30 s and at once on access events, so a removed member stops
    receiving at once; a revoked session or a deactivated person ends the
    stream at once (`event: closed`, `access_lost`). "Access events" are the
    types starting with `space.`, `person.` or `identity.` and the entities
    `space`, `space_member`, `person` and `session`
    (`ACCESS_EVENT_PREFIXES`, `ACCESS_ENTITIES` in `events/hub.rs`); a new
    event that changes who sees what must match one of them. Emitted today:
    authz's `space.*` (members, spaces) and `person.deactivated`,
    `person.admin_granted`, `person.admin_revoked`; identity's
    `identity.session_revoked` (from `session::revoke`, every revoke path:
    sign-out, `DELETE /sessions/{id}`, the console), addressed to the
    session's person. Bulk revokes (deactivation) are covered by
    `person.deactivated`.
  * Queue work in the caller's transaction: `jobs::enqueue(&mut tx,
    &NewJob::new("returns.print_label").payload(json!(..)).in_space(space)
    .unique_key(&format!("label:{case_id}")).run_at(at))` returns
    `Queued(id)` or `Duplicate` (same space and key already waiting or
    running). `jobs::cancel(&mut tx, id)` cancels a queued job or asks a
    running one to stop (people: in spaces they write).
  * Kernel areas declare jobs with `jobs::register_kernel_job(boot, spec)?`
    in their start hook, kind prefixed with the area (`identity.`,
    `files.`). Only the areas whose hook runs before `jobs` in
    `boot::start` can (identity, authz, audit, files, links, settings,
    status, events); later ones (notifications, printing) get an error at
    start-up instead of a job that never runs. Housekeeping that may be
    lost on restart can stay on `BackgroundTasks`.
  * **Schedules.** The scheduler keeps exactly one queued future
    occurrence per schedule: the next one. When a schedule changes (moved
    earlier or later, made more frequent), queued occurrences that are not
    the next one are deleted (never cancelled: a cancelled row would keep
    its time taken) and the next one is queued; a missed occurrence within
    the catch-up window still runs once, late.
  * Tell people things with `notifications::notify(&mut tx, user_id,
    &NewNotification::new("returns.drop_off_due", "Parcel to drop off")
    .body("The parcel for Zalando goes back today.").loc_args(["Zalando"])
    .data(json!({ "case_id": id })).in_space(space))` (system context, or
    the admin's or system identity's transaction), or `notify_admins`. The
    kind is the app's string key: iOS shows `<kind>.title` and
    `<kind>.body` with `loc_args` and falls back to the English text. A
    person who is inactive or cannot see the space is skipped (`None`).
    Each notification is announced to its person (`notification.created`)
    and pushed to their signed-in devices by the push worker. Every
    notification in the kernel goes through `notify`/`notify_admins`
    (identity's `identity.person_joined`, the status alerts, printing's
    job results); don't insert `core.notifications` rows yourself.
  * **Push delivery.** The worker reads the person's devices with
    identity's `session::push_targets` (signed-in app sessions with an
    APNs token, with their `sandbox`/`production` environment) and clears
    a token with `session::forget_push_token` when APNs answers
    `Unregistered` or `BadDeviceToken`. `notifications::apns` uses
    identity's `ApnsEnvironment`. Each device counts on its own: the
    sessions Apple accepted are kept in `push_sent_sessions` (migration
    1301), a retry (backoff, 5 attempts) goes only to the others, and the
    result is `sent` once a device got it and none waits for a retry.
    The provider token is re-signed every 50 minutes, and early only on
    `ExpiredProviderToken` once it is 20 minutes old (Apple's limit);
    `InvalidProviderToken` is a configuration error (logged, retried
    later, never re-signed per push).
  * Test helpers: `thuis_testkit::areas::events` (`SseReader`,
    `eventually`, `TestDb::insert_event`, `TestDb::device`), and
    `FakePushSender` with `notifications::deliver_pending`.
  * `core.notifications`: people read their own and change only `read_at`;
    inserts are admin/system. `core.jobs` rows change only through the
    kernel, apart from cancelling.
  * `core.jobs` is insertable by a signed-in person, as themselves
    (`created_by`), into a space they may write, only as a fresh `queued`
    row (no attempts, lock, error or finish time), and only without
    RETURNING. Jobs without a space are fine without a `unique_key`; a
    global unique key is admin/system only. Unique keys are per space
    (`jobs_unique_live` is on `(space_id, unique_key)`). Updates are system
    only.
  * Workers re-check the person a job or event acts as with
    `acting::as_person` before running module code, and run scheduled work
    as `acting::system()` (§2). The purge job runs as the system identity
    with the tables' normal write policies.
  * `BackgroundTasks` (in `Boot`) runs workers and cancels them on
    shutdown.
* **platform**
  * `core.files` and `core.entity_links` are space-scoped with **no system
    policy**. Write them as the acting person (ScopedDb). For
    housekeeping (garbage collection), act as the system identity or add a
    narrowly scoped policy in your range.
  * `core.files` has `UNIQUE (space_id, id)`: module references to files
    are composite (`FOREIGN KEY (space_id, file_id) REFERENCES core.files
    (space_id, id)`). `entity_links_unique` includes `space_id`. `created_by`
    on both is stamped by a trigger.
  * `core.audit_log` is append-only, so members insert without RETURNING.
    `actor_id` defaults to and must be the acting person; `via_admin` needs
    the admin; `space_id` must be a space the person can see. In system
    context `AuditEntry::actor(id)` names the person who acted (a command
    on the server: none, so the system identity).
  * `core.system_status` is system/admin only. The backup ingest is an
    agent route: `AgentAuth` plus `agent.require_permission(
    "system.backup_report")?`, then a `SystemDb` write.
  * **Files.** Upload is a raw body, not multipart: `POST
    /api/v1/files?space_id=<uuid>`, the bytes as the body, the name
    percent-encoded (UTF-8) in `X-File-Name`. The type comes from the bytes
    (PDF, PNG, JPEG, HEIC/HEIF, WebP, UTF-8 text without control
    characters); the request's `Content-Type` is ignored. Limits: 413 over
    `THUIS_FILES_MAX_MB` (checked from `Content-Length`, then while
    streaming), 415 for another type, 422 for an empty body. The space
    check (editor or owner, or the admin) runs before a byte is read.
    Downloads are always `attachment`, with `ETag: "<sha256>"`,
    `X-Content-Type-Options: nosniff`, `Content-Security-Policy:
    default-src 'none'; sandbox` and `Cache-Control: private, no-cache`.
  * **Blob store.** `<THUIS_FILES_DIR>/<aa>/<bb>/<sha256>`, written to
    `<root>/tmp/<uuid>.part`, fsynced, then renamed into place inside the
    transaction that inserts the `core.files` row, under the advisory lock
    `pg_advisory_xact_lock(0x7466696c, <first 4 bytes of the hash>)`. GC
    (hourly, as the system identity) `pg_try_advisory_xact_lock`s the same
    key, re-checks references and deletes while holding it. Rows deleted
    within 30 days still reference their blob; older ones are hard-deleted
    by GC first. Leftover temp files older than a day are removed. Nobody
    else writes under `THUIS_FILES_DIR`.
  * **Links** resolve both records through `core.entity_kinds` (kind →
    table, plus the kinds' read/write permissions) as the acting person:
    both must be visible, not deleted and in the same space (422
    otherwise). A record's table needs `id`, `space_id`, `deleted_at`.
  * **Status incidents.** A check with alerts tells the admin once when it
    goes `failed`/`warning` (`incident_at` is set) and once when it is `ok`
    again; nothing in between. The watchdog (every 15 minutes) fails
    `backup.offsite` after 26 h and `backup.dump` after 7 h without a
    success, counted from the last success or, if none, from when the check
    was first watched. Notification kinds: `system.backup_failed`,
    `system.backup_overdue`, `system.backup_recovered`,
    `system.storage_low`, `system.storage_recovered`; `data` has `check`,
    `job`/`hours` or `free_percent`, and `loc_args`. They go to every
    active admin through `notifications::notify_admins` (listed in the app
    and pushed).
  * **Audit** reads are admin only (`GET /api/v1/audit`, newest first;
    `after` is the last id of the previous page). Members get no access
    log.

How to use the platform from another area or a module:

* **Audit every change**, in the same transaction, after the Rust-side
  check that produced a `Decision`:
  `audit::record(&mut tx, AuditEntry::new("returns.case.dropped_off").entity("returns.case", id).space(space_id).details(json!({..})).via(&decision)).await?`.
  The action is `<area|module>.<entity>.<verb>`; `details` is a small
  object without secrets. System work uses `audit::record_system` with a
  `SystemTx` (add `.actor(user_id)` when a person caused it); code that
  may run in either uses `audit::record_in` (the `AuditTx` trait).
* **Store a file** you produced (a label, a scan):
  `let store = state.services().require::<FileStore>()?; let staged = store.stage_bytes(&bytes).await?;`
  then, in the person's transaction,
  `files::create(&mut tx, &store, staged, NewFile { space_id, name: Some("label.png") }).await?`.
  Stage before `begin()` so no transaction waits on disk I/O. Reference it
  with a composite foreign key `(space_id, file_id)`. Serve it through
  `/api/v1/files/{id}/content`; never build paths yourself. **A file that
  belongs to your records** names their kind: `NewFile { owner:
  Some("returns.case"), .. }`, or `files::adopt(&mut tx, &actor, file_id,
  "returns.case")` for an upload made for your record (a receipt): it
  takes only the acting person's own live upload that is plain (or
  already of that kind) and has no live links, and returns `false`
  otherwise. Refuse then (returns: 422 `returns.receipt_in_use`); never
  take over another member's file or one in use, and never trust a link
  alone to say a file is yours: check `owner_kind`. The
  `/files` routes then require that kind's read permission to list or
  download it and its write permission to rename or delete it, so a
  member without `returns.read` cannot fetch a return label through
  `/files`. `owner_kind` never changes once set (a trigger). The generic
  `/api/v1/links` API treats such a file as your kind: it hides its links
  from members without your read permission and never links or unlinks
  it (422; your module does that with `links::link`). Code that
  shows a file to a person outside your module's checks uses
  `files::get_visible`. Files your module stored before it named their
  kind get it from a migration of yours (inventory 3001, returns 4002 and
  4003: temporary `TO thuis_owner` policies, the `UPDATE`, then `DROP
  POLICY`, all in the migration's transaction).
* **Purge and files.** The 30-day purge deletes rows, not blobs; when your
  records own files, release them in an `AFTER DELETE` trigger of your own
  (soft-delete the `core.files` rows nothing else uses), as returns does
  (migration 4001, narrowed in 4003), so the files area purges them in
  turn. Release only files linked with your own relation, and skip any
  your other records or a live link still use: a link alone does not make
  a file yours.
* **Make your records linkable**: in your own migration,
  `INSERT INTO core.entity_kinds (kind, table_name, read_permission, write_permission) VALUES ('returns.case', 'returns.cases', 'returns.read', 'returns.write');`.
  Then `links::link(&mut tx, &NewLink { from, to, relation })`,
  `links::links_of(&mut tx, &EntityRef::new(kind, id))` and
  `links::unlink(&mut tx, link_id)` work as the person (your module checks
  its own permissions first; the HTTP routes check the kinds' permissions).
* **Add a setting**: a `pub const SETTINGS: &[SettingDef]` in your crate
  (key `<module>.<name>`, scopes, JSON default, validator with a
  plain-words message). Kernel lists go in `settings::SOURCES`; a module
  crate cannot be listed there (it depends on the kernel), so the first
  module with settings adds a `Module::settings()` hook (the remaining
  `TODO(integration)` in `settings/mod.rs`).
  Read it with `settings::effective_as::<T>(&mut tx, key, Some(space_id), Some(user_id))`
  (person > space > household > default). The routes are generic; nothing
  else to add.
* **Report a health check** from kernel code:
  `status::record(&mut system_tx, "returns.carrier_sync", &Observation { .. })`
  (no alerts), or `status::record_with_alerts(.., &(opened, recovered), now)`.
  It appears on `GET /api/v1/system/status`.
* **Keep a secret** (an API token): `secrets::from_services(state.services())?`
  gives the `SecretBox`; `seal(plaintext, "<module>.<what>[:<row id>]")`
  returns text to store, `open_string(..)` gives it back. Set
  `THUIS_MASTER_KEY_FILE` to a `chmod 600` file with 32 random bytes, or
  64 hex characters per line (first line encrypts, later lines only
  decrypt, for rotation).
* **printing**
  * `printing.printers`: registered by the agent's heartbeat (by `name`),
    bound to the agent session that registered it last; claims need that
    binding. Another agent may take a printer over only when the bound
    session is no longer active (revoked, expired, its person inactive),
    belongs to the same person, or the new agent's person is an active
    admin; otherwise the heartbeat is a 409, so one person's
    `printing.agent` token cannot capture another's printer (and the
    labels with it). A takeover is audited (`printing.printer_taken_over`,
    with both session ids). Readable by every signed-in person, written by
    system/admin.
    `printing.print_jobs`: space-scoped (§4), `UNIQUE (space_id, id)`, no
    DELETE grant and no soft delete (`cancelled` instead).
  * People's routes act as the person (`Db`, RLS: viewer reads, editor
    prints and cancels). Agent routes take `AgentAuth` plus
    `printing.agent` and use `SystemDb` under two narrow system policies on
    `print_jobs` (read, update). The `print_jobs_guard` trigger allows only
    the status machine: people `queued → cancelled`; system `queued → sent
    | expired`, `sent → printed | failed`. Request columns never change,
    the label (`payload`) may only be cleared once final, and sending an
    expired job fails (23514, `print_jobs_expiry`).
  * A job expires two minutes after it was created (`expires_at`, checked
    in the table). Reads show a queued job past that as `expired` at once;
    the claim refuses it; the `printing.housekeeping` task (every 30 s)
    makes it final and tells its creator. A sent job without a result
    after 10 minutes becomes `failed` ("The print agent did not report
    back."). Labels of jobs finished more than 7 days ago are cleared.
  * Idempotency: `UNIQUE (created_by, idempotency_key)` plus a SHA-256 of
    the request. The same key and request from the same person returns
    the same job (`Idempotent-Replayed: true`); the same key with another
    request is a 422; another person's key is unrelated.
  * Refusals the apps word themselves carry a reason (§ errors):
    `printing.no_printer` (409, no printer set up yet; a return's print
    passes it on), `printing.key_reused` (422 another request under the
    key, 409 a job the person can no longer see),
    `printing.not_cancellable` (409, `params.status` the job's).
  * Raw ZPL (`source.type = "zpl"`) is admin-only: it can change printer
    settings for good. People send `test` or `image` (PNG/JPEG ≤ 10 MB,
    fitted to 812×1218 keeping its aspect, exact when already that size,
    threshold at 128, no dithering, EXIF orientation applied). `submit`
    checks the space and the printer before decoding an image (a person
    without access gets the 403 without making the server render), and at
    most `IMAGE_RENDERS` (2) images are rendered at once in the process.
  * Every status change emits `printing.job_updated` (`entity
    'printing.job'`, payload `{status}`); creating and cancelling are
    audited (`printing.job_created`, `printing.job_cancelled`, `via_admin`
    when the admin acts outside their spaces); printed, failed and expired
    jobs notify their creator (`printing.job_printed`, `job_failed`,
    `job_expired`, data `{job_id, space_id}`, English text as fallback).
    The writers in `printing/record.rs` call `audit::record`,
    `events::emit` and `notifications::notify`, so job updates reach the
    people's `GET /api/v1/events` stream.
  * Access checks (`printing.print` plus an editor role, or the admin)
    use `authz::require`, as files, links and settings do.
  * `printing::PERMISSIONS` lists `printing.print` for the authz sync;
    `printing.agent` is an agent scope (`AGENT_SCOPES`).
  * The SSE stream ends when the server shuts down via `Hub::shutdown()`
    (the kernel's task cancellation token, which `thuis serve` cancels as
    soon as the shutdown signal arrives) and when the agent's session is
    revoked (checked every 5 s).
  * How to print from another area or a module (the person must hold
    `printing.print` and be an editor in the space):

    ```rust
    use thuis_kernel::printing::{self, Hub, PrintRequest, Source};

    let hub = state.services().require::<Hub>()?;
    let submitted = printing::submit(&db, &actor, &hub, state.clock().now(), PrintRequest {
        space_id,
        printer_id: None,              // the household's printer
        source: Source::Image(png),    // or Source::Test
        copies: 1,                     // 1..=5
        idempotency_key: key,          // one per tap, from the client
    })
    .await?;
    // submitted.job.id: poll GET /api/v1/printing/jobs/{id} or watch
    // printing.job_updated events.
    ```

    `printing::status(&db, &actor)` says whether a label sent now would
    print (`ready`, plus `computer_off`, `printer_off` or `not_set_up`).
    Return labels from PDFs come later as a new `Source` variant
    (`#[non_exhaustive]`): rasterise the crop, then `raster::fit` and
    `zpl::graphic_label`.
  * The print agent (`bins/thuis-print-agent`) is installed by hand on the
    printer's computer; see `deploy/print-agent/README.md`. Its token comes
    from `thuis admin agent-token --name print-agent --scope
    printing.agent`. Before each label it asks `lpstat`; a printer that is
    off, stopped or missing fails the label at once. It prints with `lp -o
    job-cancel-after=<seconds left>` so CUPS never prints a label after
    it expired. Only a 401/403 problem document from Thuis stops the agent
    (exit 78); the same status from Cloudflare or a proxy (not
    `application/problem+json`) is retried like a network error.
* **inventory** (contract: `docs/contracts/inventory.md`; module docs in
  `modules/inventory/src/lib.rs`)
  * Tables in schema `inventory` (3000): `places`, `containers`, `items`,
    `tags`, `item_tags`, `item_photos`, `qr_bindings`, `departures`. Every
    table has the §4 columns plus `sync_xid xid8` (set by
    `inventory.stamp_sync_xid()` on insert and update: the sync's change
    marker), `UNIQUE (space_id, id)` and composite foreign keys
    `DEFERRABLE INITIALLY IMMEDIATE` (moves run `SET CONSTRAINTS ALL
    DEFERRED`). Search uses `pg_trgm` (`CREATE EXTENSION ... WITH SCHEMA
    public`; its functions belong to the bootstrap superuser, so the
    catalog test skips extension members) and Dutch full text
    (`pg_catalog.dutch`) over a precomputed, accent-folded `search_doc`.
  * Module code may not name `PgConnection` (architecture test): helpers
    take `&mut ScopedTx` and run queries on `&mut **tx`.
  * Every handler: `actor.require_permission("inventory.read" |
    "inventory.write")`, then `authz::require(.., space, Access::Write)`
    for writes (the decision goes to `audit::record(..).via(..)`); RLS
    checks again (`core.can_access`). Single-row GETs return soft-deleted
    rows too (for undo); lists show live rows only.
  * Drop zone: one `kind = 'drop_zone'` place and container per space,
    made on first use (`dropzone::ensure`, idempotent under concurrency);
    it cannot be renamed, deleted, moved, labelled or given containers
    (409). Items may be unnamed (`name = ''`, today's quick snaps).
  * Moves between spaces keep ids, re-create photo files in the target
    space from the same blob, map tags by `normalized_name`, give clashing
    short codes a new one, and write `departures` (pruned after 30 days by
    the `inventory.prune_departures` job, 04:10).
  * `Idempotency-Key` on item and photo creates (`request_keys.rs`,
    `inventory.request_keys`, migration 3003; contract: inventory.md,
    "Idempotency-Key"): printing's rules, per person and key, 30 days.
    The key is claimed (`INSERT .. ON CONFLICT DO NOTHING`) in the
    transaction that makes the row, after the checks and (photos) after
    the last byte, and completed there with the exact response body, so
    a replay answers byte for byte and a failed or cut-off request leaves
    the key free. The table is bookkeeping: no `version`, `deleted_at` or
    `sync_xid` (not synced, not purged by `system.purge`); the
    `inventory.prune_request_keys` job (04:20) deletes keys older than 30
    days. A new keyed create uses the same `claim` / `complete` /
    `replay` helpers and a new `operation` value (a migration widens the
    CHECK).
  * Sync (`GET /inventory/sync`): keyset pages by id per table in
    `REPEATABLE READ, READ ONLY` transactions; the cursor is base64url JSON
    `{v, x (pg_snapshot_xmin), s (spaces), q (scope), d (database oid), t}`.
    Any change committed after a sync's first snapshot has `sync_xid >=
    x`, so the next sync gets it; duplicates are harmless.
  * Imports share `import::apply` (one transaction, ids kept, the later
    `updated_at` wins, never overwrite a newer change, a re-run changes
    nothing). A row's time up to five minutes ahead (`CLOCK_SKEW`) is
    stored as given, on update too, and inventory tables keep `updated_at`
    from going back (`inventory.touch_versioned`, migration 3002, instead
    of `core.touch_versioned`): so the stored time is never below the
    bundle's and a re-run finds nothing newer. A new inventory table uses
    `inventory.touch_versioned` for its `_touch` trigger. The CLI acts as
    the system identity (`db.scoped(acting::
    system())`) with `Decision::AllowedViaAdmin`; the household SQLite is
    copied (with its WAL) to the file store's `tmp/` and the copy opened
    read-only (`rusqlite` 0.43, `bundled`: its `libsqlite3-sys` must be
    the one sqlx already locks). Recovery codes are read from a file or
    stdin only and kept in `Zeroizing` buffers.
  * How to: **add an inventory field**: migration (3001+), the row
    struct in `model.rs`, `rows.rs` queries, the sync query in `sync.rs`
    (all columns are sent), the import bundle if today's app has it.
    **Regenerate the fixtures**: `cd home-server && node --import tsx
    ../backend/modules/inventory/tests/fixtures/make_household.mts ..
    ../backend/modules/inventory/tests/fixtures/household-v7.db` (today's
    own migrations and repositories write the file; ids change each run,
    the tests read them from the file).
* **ops** (details and the runbook: `deploy/README.md`)
  * The Docker build context is `backend/`
    (`crates/db/src/bootstrap.rs` uses `include_str!` on
    `deploy/postgres/initdb/01-roles.sql`). Builds use `SQLX_OFFLINE=true`.
    Each Dockerfile has its own `Dockerfile.dockerignore` next to it.
  * Start order in `deploy/truenas/compose.yaml`: `thuis-db` healthy →
    `thuis-predump` (a dump of every database; it must succeed) →
    `thuis-migrate` (`thuis migrate`, the only container with the owner's
    URL) → `thuis-api` (`thuis serve`, app URL only). `serve` with both
    URLs still works for dev. The URLs reach the containers as Docker
    secrets (`THUIS_DATABASE_URL_FILE`, `THUIS_MIGRATION_DATABASE_URL_FILE`;
    Pocket ID's `DB_CONNECTION_STRING_FILE`), never as variables.
  * Migrations only go forward, and an older binary refuses a newer
    database: `migrate::status` reports applied versions inside the plan's
    ranges that the binary does not know as `newer` (not current, so
    `/readyz` is 503 with `newer_migrations`), and `migrate::run` refuses
    with `DbError::NewerDatabase`. Versions outside every range (a module
    left out) stay `unknown` and harmless. Rolling back means restoring the
    pre-upgrade dump (`deploy/README.md`, "Rolling back").
  * Secrets in `config/secrets/` (`make-secrets.sh`, which also gives every
    file there to 568:568, mode 0600, when run as root): the database
    connection URLs (`thuis_database_url`, `thuis_migration_database_url`,
    `pocket_id_database_url`, rewritten from the passwords each run),
    `master_key` (64 hex
    characters, `THUIS_MASTER_KEY_FILE`), and the empty placeholders
    `oidc_client_secret`, `pocket_id_api_key` and `apns_key.p8` for the
    owner to fill. Compose passes the identity and APNs variables only when
    their switch in `thuis.env` is set (`${THUIS_OIDC_CLIENT_ID:+...}`,
    `THUIS_POCKET_ID_API`, `THUIS_APNS_KEY_ID`), so an empty placeholder
    never turns a feature on.
  * Every container runs as 568:568 (the TrueNAS apps user), read-only root
    file system, `cap_drop: ALL`, `no-new-privileges`, with a memory limit.
    `thuis-db` sits on an `internal` network without egress; only
    `thuis-api` and `pocket-id` join the cloudflared tunnel network, only
    `thuis-backup` the `egress` network (for R2).
  * Database roles beyond `thuis_owner`/`thuis_app`, created by
    `deploy/postgres/initdb/03-service-roles.sh` in production only:
    `thuis_backup` (`BYPASSRLS` + `pg_read_all_data`, for `pg_dump`, since
    FORCE RLS also binds the owner) and `pocketid` with its own `pocketid`
    database (Pocket ID's accounts and passkeys are in the same dumps and
    restore tests). The init scripts read passwords from `*_FILE` secrets.
  * `thuis healthcheck [--live]` (`bins/thuis/src/healthcheck.rs`) probes
    `/readyz` (`--live`: `/healthz`) on `THUIS_BIND`, exit 0 or 1. The
    distroless image has no shell or curl; this is its `HEALTHCHECK`.
  * thuis-backup (`deploy/backup/`) reports every run to
    `POST /api/v1/system/backup-reports` (contract 7) as job `dump`,
    `predump`, `offsite`, `check` or `restore_test`, with an agent token of
    scope `system.backup_report` from
    `/run/secrets/backup_agent_token`. A report the API does not take
    (no answer, or any status but 2xx, 400 and 422) is kept in
    `/backups/.state/reports` (at most 50) and sent before the next job's
    own; a 400 or 422 is logged and dropped. `message`
    is plain English for the System page, at most 1000 characters;
    `snapshot` is the dump file name (dump, predump) or the restic
    snapshot id (offsite, check, restore_test); `bytes` the dump size or
    the data processed.
  * The restore test restores the newest dumps from the newest off-site
    snapshot into a throwaway Postgres 18 (initdb in the container), runs
    `thuis verify` (and `thuis migrate` first when the dump predates the
    image's migrations), then removes it. A `thuis verify` that fails
    fails the test.
  * CI: `.github/workflows/backend.yml` (at the repository root, next to
    the app's `ci.yml` and `release.yml`) runs `scripts/ci.sh` against a
    postgres:18 service and `deploy/ci/check-deploy.sh`; on `main` it
    pushes `ghcr.io/<owner>/thuis` and `thuis-backup`, tagged
    `sha-<7 chars>`. `scripts/ci.sh` adds `--locked` when `CI=true` and
    takes `THUIS_TEST_THREADS`.

* **render** (crate `thuis-render`; the contract, with every rule and
  number, is `docs/contracts/render.md`; module docs in
  `crates/render/src/lib.rs`, `pdfium.rs`, `worker.rs`, `suggest.rs`)
  * **Process model.** `PdfiumRenderer` never opens a PDF in the server:
    each operation starts `thuis render-worker --library <path>
    --memory-limit-bytes <n>` (the server's own binary), sends one framed
    request on stdin and reads one framed response from stdout. At most 2
    workers at once (a semaphore; waiting is not timed), 20 s each (then
    `SIGKILL`, `RenderError::Timeout`). The worker runs before any tokio
    runtime or logging starts (`main` is synchronous for it), with an
    empty environment and `/` as its directory. Of a PNG or JPEG the
    server reads only the header (`raster::image_size`: size limits and
    the 256 MiB decoding budget, a progressive JPEG's coefficients
    included); the pixels are decoded in the worker too (no pdfium).
    Work there must fit 512 MiB beside a full decode: never a second
    full-size copy (shrink or make gray first, turn upright after: see
    `raster.rs`). A worker that runs out of memory anyway is
    `PageTooLarge` (422), not `Internal`.
  * **Sandbox.** The worker sets `RLIMIT_AS` 512 MiB, `RLIMIT_CORE` 0,
    `RLIMIT_FSIZE` 0, `RLIMIT_CPU` 60 s, `PR_SET_PDEATHSIG` `SIGKILL` and
    `oom_score_adj` 1000 (the OOM killer takes a worker before the
    server), loads `libpdfium.so`, then restricts itself with Landlock (no
    file access, no TCP bind/connect, no abstract sockets or signals out
    of the process) as far as the kernel supports it (5.13 / 6.7 / 6.12;
    best effort: a kernel or container without it keeps the limits). It
    keeps stdout for the protocol and points fd 1 at stderr; its stderr
    (first 4 KiB, never document text) is logged at `warn` by the server.
    Not covered by Landlock: UDP and pathname Unix sockets (pdfium has no
    networking code; the worker has no reason to reach them).
  * **pdfium**: pdfium-binaries `chromium/8179` (linux x64, glibc; needs
    nothing but glibc) through `pdfium-render` 0.9 (dynamic binding,
    feature `pdfium_8179`). Pinned twice, version and SHA-256, in
    `scripts/fetch-pdfium.sh` (development, CI) and
    `deploy/docker/Dockerfile` (`ARG PDFIUM_VERSION`, `PDFIUM_SHA256`;
    BuildKit `ADD --checksum`); `deploy/ci/check-deploy.sh` fails when
    they differ. To update: pick a release, take the asset's SHA-256
    (`gh release view chromium/<n> -R bblanchon/pdfium-binaries --json
    assets`), change both pins and the `pdfium_<n>` feature in the root
    `Cargo.toml` (if pdfium-render has it; else the newest below), run the
    render tests (they decode barcodes, so a rendering change shows).
    The image has the library at `/usr/local/lib/libpdfium.so` and sets
    `THUIS_PDFIUM_LIBRARY` to it. pdfium starts after the sandbox, so it
    never reads system fonts: unembedded fonts use its built-in ones,
    everywhere alike.
  * **Running it locally.** `scripts/fetch-pdfium.sh` downloads the
    library once to `~/.cache/thuis/pdfium/8179/lib/libpdfium.so` and
    prints the path; point `THUIS_PDFIUM_LIBRARY` at it for `thuis
    serve`. Without it the server starts anyway and PDF operations
    answer `RendererUnavailable` (returns: 503 "Label printing isn't set
    up on the server."; PNG and JPEG labels still work). `serve` checks
    the renderer once at start-up (`PdfiumRenderer::self_check`, a real
    worker reading a built-in one-page PDF) and records the system check
    `render.pdfium` ("Label printing" on the console's System page) with
    the reason; it also logs it. A relative `THUIS_PDFIUM_LIBRARY` stops
    `serve`, naming the variable.
  * **Tests.** `cargo test -p thuis-render --all-features`: the real
    renderer on PDFs written by the tests (`tests/support/`: hand-made
    PDFs with vector Code 128 and QR codes from rxing's encoders, text,
    dashed cut lines, `/Rotate`, raster images, encryption, form-XObject
    bombs), decoding the barcodes from the one-bit output with rxing.
    They find pdfium through `THUIS_TEST_PDFIUM_LIBRARY`, else the fetch
    script's cache, and skip with a note without it; `scripts/ci.sh`
    fetches it first and CI sets `THUIS_TEST_PDFIUM_REQUIRED=1` (a
    missing library fails). The worker-failure, image and sandbox tests
    need no pdfium; they use the crate's own `thuis-render-worker`
    binary (`src/bin/worker.rs`, with `--test-hang`, `--test-crash`,
    `--test-alloc`, `--test-sandbox`). Rendered labels are saved as PNGs
    in `target/tmp/` for looking at. `bins/thuis/tests/render_print_path.rs`
    proves `label.png()` goes through the kernel's raster path unchanged
    into `^GFA`, and that `thuis render-worker` renders.
  * **Measured** (release, per operation, including process start and
    loading pdfium; `cargo test -p thuis-render --release --test pdf
    measure -- --ignored --nocapture`): a vector A4 return-label page
    (10 KiB): inspect 1-2 ms, suggest 5 ms, preview (1200 px) 5 ms, label
    8 ms, 8-17 MiB peak worker RSS; the same page as a 200 dpi full-page
    scan (3.8 MiB): 3 / 15 / 18 / 16 ms, 15-32 MiB. Real carrier PDFs
    (embedded fonts and images) sit between the two.
  * **Field guesses** never guess wildly: a number whose format names its
    carrier is trusted; ambiguous digits need the carrier's name as a
    whole word, or a "tracking number:" label. Mondial Relay, Vinted Go
    and Homerr map to `Carrier::Other` (returns stores carriers in a
    fixed list). The app pre-fills at confidence 0.6 or more.
* **recognize** (module docs in `modules/recognize/src/lib.rs`; contract
  `docs/contracts/inventory.md`, "Recognition")
  * `POST /api/v1/recognize[?name_hint=]` takes the photo as the raw body
    (JPEG, PNG, WebP or GIF, at most 5 MiB) and answers
    `{outcome: suggested|unrecognized, suggestion}`; `GET
    /api/v1/recognize/status` says whether a key is set up. Both need
    `inventory.write` (admin passes); the module declares no permission
    of its own, so its tests register a stand-in that declares
    `inventory.read` and `inventory.write` for the presets to count.
  * The type sent to the API is read from the bytes (the API rejects a
    declared type that does not match). `Content-Type` may be one of the
    four, `application/octet-stream` or absent; anything else (HEIC) is
    415 before reading. 413 over 5 MiB (by `Content-Length`, and while
    reading), 422 empty, cut off, or a `name_hint` over 80 characters.
    Each has a reason (`recognize.photo_type`, `photo_too_large` with
    `max_bytes`, `photo_empty`, `photo_cut_off`, `hint_too_long` with
    `field` and `max`), as busy, too many and not set up do.
  * The prompts (`src/prompt.rs`) are today's word for word; change them
    in one place and keep the unit tests' spot checks. The request uses
    `anthropic-version: 2026-10-21`, `output_config.effort: low` and a
    JSON schema (structured outputs); no `temperature`, `top_p`, `top_k`
    or `thinking`. The answer is read from the first text block (thinking
    blocks may come first); `stop_reason: refusal`, no text or text that
    is not the schema's JSON is `unrecognized`, never an error.
  * Cost guard, in memory (reset on restart): per person 6 a minute and
    60 an hour, the household 500 a day (429 `too_many_requests` with
    `Retry-After`); only photos that pass the checks count. At most 4
    calls at once; the 5th waits up to 5 s, then 503 busy and its count
    is given back. 20 s per call in all, with one retry after a 529 or
    5xx when time is left.
  * Errors are 503 `unavailable` in plain words: not set up (no key; no
    call is made), busy (API 429/529, `Retry-After` from the API, at
    most 60 s), not working (5xx, 401/403, other 4xx, network), took too
    long. The API's own message is never passed on or logged (it could
    echo the request); the status, `error.type` and request id are.
  * The key (`THUIS_ANTHROPIC_API_KEY_FILE`) is read once at start into
    `ApiKey` (zeroized, `Debug` prints `[redacted]`), sent only as the
    `x-api-key` header (marked sensitive). Logs carry outcome, latency,
    model, token counts, image size and type, attempts and whether a hint
    was given; never the image, the hint, the suggestion or the key
    (`tests/logs.rs` checks with every crate logging at TRACE).
  * No audit rows: a suggestion changes nothing.
* **returns** (module `thuis-returns` in `modules/returns/`; the contract
  is `docs/contracts/returns.md`, the label renderer `crates/render/`)
  * Seven tables in `returns`, each space-scoped (§4) with
    `by_space_read` / `by_space_write`: `shops`, `templates`, `cases`,
    `labels`, `timeline`, `prints`, `reminders_sent`. Children reference
    their case by `(space_id, case_id)` with `ON DELETE CASCADE`;
    `cases.label_id` is `SET NULL`. Timeline and reminder rows are written
    once: no UPDATE or DELETE grant to people. Entity kind `returns.case`
    (`core.entity_kinds`), so a drop-off receipt is a `core.entity_links`
    row (`returns.case` → `core.file`, relation `receipt`) to a file of
    `owner_kind 'returns.case'`: only the person's own unused upload is
    adopted (`files::adopt`; else 422 `returns.receipt_in_use`), and the
    case shows only a receipt link whose file returns owns (the generic
    links API can neither make nor remove one).
  * The state machine lives in `rules.rs` (pure, unit-tested): `check`
    refuses a transition with 409, a sentence and a reason; `actions`
    lists what is allowed (`ReturnsCase.actions`, so apps and console
    never offer a button the server refuses): for the person the row was
    read for, so `CaseRow::into_case` takes the `Actor` and the row
    carries `core.can_access(space, true)`; `rules::Rights` is the
    permission and role half (`returns.write`; `returns.print` and
    `printing.print`), as `authz::require` checks them; a shop may refund before
    the drop-off, so "still to drop off" is `needs_drop_off` (status and
    `dropped_off_on`), never the status alone; every accepted one is a
    timeline row with the actor, plus an audit row and an event. A partial
    refund keeps the case open (`partly_refunded`); reopening goes back
    to where the case was (`reopen_to`). Dates are Brussels days
    (`rules::today`); due dates come from the case, then the shop, then 14
    days, and never fall before the drop-off. A drop-off deadline is
    either set by a person (`drop_off_by_set`) or derived from the shop,
    and a derived one follows the shop, the request day and the shop's
    `drop_off_days`. Only a `drop_off_by` in the request sets it, so a
    form that shows the day sends it only when changed (the console
    compares with the `drop_off_by_was` it rendered); 4004 marked the
    days stored before 4001 that differ from the derived one as set.
  * `GET /cases` pages with its own `ReturnsCasePage`: `next_after` is an
    opaque string, the last id for `sort=id` and the last place in the
    order (`due.<rank>.<day>.<id>`) for `sort=due`, so a case that moves
    or goes between pages skips nothing; any other `after` is 422
    `returns.list_restart`. The console pages through it itself
    (`all_pages` wants `Page<T>`).
  * Labels: the upload is sniffed (PDF, PNG, JPEG; 20 MB; checked from
    `Content-Length` and again while reading) and stored as a core file;
    the frame comes from a matching template (then nothing else is
    asked of the renderer), else the renderer's suggestion on the page
    that looks most like a label among the first four (label-sized page,
    drawn outline, tracking number, content found, less text, earlier
    page: `labels::label_likeness`), else `Crop::fit`. A page the
    renderer cannot answer for is skipped (a timeout stops the asking;
    busy fails the import). What was found is kept per page for Fit;
    `GET /labels/{id}/pages/{i}/suggestion` works out any other page on
    demand without storing it (storing would bump the version the frame's
    `If-Match` carries). The 812×1218 render is stored as a second file. Previews of a page go through the renderer, the label
    preview is the stored render: the bytes that print. The renderer is
    only ever `Arc<dyn Renderer>` (`ReturnsModule::new`); tests use
    `FakeRenderer` (feature `testing`), production `PdfiumRenderer` from
    `bins/thuis/src/registry.rs` (`THUIS_PDFIUM_LIBRARY`).
  * Printing: `print::print_case` needs `returns.print` and
    `printing.print`, an open case with a label and an `Idempotency-Key`
    (1-100 visible ASCII). The same key from the same person is the same
    print (`replayed: true`; a replay that still has to submit checks the
    permission, the open case and the label again); a print within 10
    minutes of one of the same label and frame needs `confirm: true`, else
    409 `/problems/recently-printed` ("Send it again?" while it hasn't
    come out). The check and
    the `returns.prints` row are one SERIALIZABLE transaction, so of two
    taps one prints. The kernel job's key is `returns:{case}:{key}`. An
    offline printer still queues the job (the answer's `printer.ready`
    is false); a failed submission marks the print `failed` and the same
    key may try again. The `print_status` subscription to
    `printing.job_updated` moves the print forward only (never back) and
    the case to `printed` once.
  * Reminders: job `returns.reminders`, `0 9 * * *` in Brussels. One
    transaction per case; `reminders_sent (case, kind, sent_on)` makes it
    idempotent per case, kind and day. Notifications (`returns.drop_off_due`,
    `returns.refund_due`, `returns.refund_due_yesterday` for the first
    overdue day, `returns.refund_overdue`; `loc_args` and English text as
    in the contracts README) go to the owner of a personal case, or in a
    shared space to the case's owner and the person who added it, each
    only while active, a member (unexpired) or the admin, and holding
    `returns.read`; when neither can be told, to every such member of the
    space. A reminder nobody got is rolled back (no `reminders_sent` row,
    no timeline entry), so a later run that day can still send it.
  * Permissions: `returns.read` (lists, details, previews, summary),
    `returns.write` (everything that changes), `returns.print`. Writes in
    a space also need an editor role (RLS); the admin may act in anyone's
    personal space and is audited `via_admin`.
  * How to read the returns state from another module or a console page:
    the `pub` functions take a `ScopedDb` and the `Actor`, check access
    themselves and return the API types, for example
    `cases::list_cases(&db, &actor, now, &query)`,
    `cases::get_case(&db, &actor, now, id)`,
    `summary::summary(&db, &actor, now, scope)`,
    `print::list_prints(&db, &actor, case)`. Change a case only through
    the action functions (`cases::drop_off`, `refund`, `cancel`, ...), so
    the timeline, audit and events stay complete.
  * How to render something else with the label renderer: take the
    `Arc<dyn Renderer>` the binary builds (`registry::label_renderer`),
    make a `Document::new(bytes, media_type)?` and a `Crop`, then
    `render_label(&doc, &crop).await?` gives a `LabelBitmap` whose `png()`
    is exactly what `printing::submit(.. Source::Image(png) ..)` prints
    (`raster::image_to_bitmap(png)` equals `packed()`). Map a
    `RenderError` to the API with `errors::render_error`.

## 12. Deploying: what other areas need to know

The production stack is `deploy/truenas/compose.yaml`; `deploy/README.md`
is the runbook. When your area needs something at run time:

* **A new environment variable** for `thuis serve`: add it to the
  `thuis-api` `environment:` in `deploy/truenas/compose.yaml`, with a
  `${VAR:-default}` read from `thuis.env` when the NAS owner may change it,
  and to `deploy/truenas/.env.example` with a one-line comment. Variables
  `thuis migrate` reads go on `thuis-migrate` too.
* **A new secret** (a key, a client secret): never in an environment
  variable or `thuis.env`. Read it from a file (`THUIS_X_FILE`, absolute
  path). Add a generator to `deploy/truenas/make-secrets.sh` (it writes
  0600 files into `config/secrets/` and never overwrites one), a
  top-level `secrets:` entry and a `secrets:` line on the service in
  `compose.yaml`, and say in `deploy/README.md` whether it belongs on the
  recovery sheet (anything that cannot be regenerated without data loss).
  `thuis-backup` never sees `config/secrets/`.
* **Files on disk**: only under `THUIS_FILES_DIR` (`/data/files`, the
  `files` dataset, backed up off-site). The API's root file system is
  read-only; `/tmp` is a 64 MB tmpfs.
* **Native libraries**: the runtime image is
  `gcr.io/distroless/cc-debian13` (glibc, libgcc, CA certificates, tzdata;
  no shell, no OpenSSL). A crate that needs a C toolchain or headers at
  build time (`aws-lc-sys` needs `cmake`, `openssl-sys` needs
  `libssl-dev`; prefer rustls) needs an `apt-get install` in the
  `builder` stage of `deploy/docker/Dockerfile`. A shared library at run
  time is copied into the runtime stage, pinned by version and checksum,
  as pdfium is (the `pdfium` stage, `ARG PDFIUM_VERSION`/`PDFIUM_SHA256`).
* **A new long-running process or port**: there is none outside
  `thuis serve`. Background work runs in `BackgroundTasks`; agents (the
  print agent) run elsewhere and reach the API through the tunnel with
  their own token.
* **A new database role or extension**: add it to
  `deploy/postgres/initdb/` only if every environment needs it (01 and
  02 run in dev, CI and tests too; 03 is production only), and remember
  that a fresh NAS database runs these once; an existing one needs the
  change by hand (say how in `deploy/README.md`).
* **Health**: `thuis-api` is healthy when `/readyz` is 200 (database up,
  no pending or failed migrations). Keep `/readyz` cheap.
* **Building and checking locally**: see "For development" in
  `deploy/README.md` (`deploy/local/run-local-test.sh` runs the whole
  stack on 127.0.0.1:18180-18181 and tears it down).

## 13. Admin web console

The household admin's screens: server-rendered HTML under `/admin`
(Cloudflare Access protects that prefix, so nothing of the console lives
elsewhere). Code: `crates/api/src/console/`, one file per section
(`overview.rs`, `people.rs`, `spaces.rs`, `presets.rs`, `system.rs`,
`printing.rs`, `account.rs`, `sign_in.rs`), plus:

| File | What it holds |
|---|---|
| `mod.rs` | the router, the gate, the `Console` extractor, `Fields` (form bodies), `ConsoleError`, the security headers |
| `layout.rs` | the page frame (`document`), `Section`, and the parts every page uses: `page_head`, `alert`, `notice`, `flash`, `named`, `empty`, `pill` + `Tone`, `ago`, `moment`, `confirm` + `Confirm`, `action_button`, `section_root` |
| `strings.rs` | every word on every page (`Strings`, `EN`); Dutch is a second `static NL: Strings` and a line in `for_locale` |
| `time.rs` | Europe/Brussels times: `ago` ("just now" up to 20 seconds, "40 seconds ago", "5 minutes ago", "yesterday 19:37"), `until`, `date`, `clock`, `day` ("today", "tomorrow", "28 Dec", "2 Jan 2027"), `full_day`, `today`, date inputs |
| `assets.rs`, `assets/` | `console.css`, `console.js`, `label-editor.js` (the returns frame editor), vendored htmx; served from `/admin/assets/<stem>.<hash>.<ext>` |

It lives in `thuis-api` (not a crate of its own) because it calls the
kernel exactly as the JSON handlers do, with the admin's `ScopedDb` and,
where a JSON handler uses one, `state.db().system()` (invites, members,
jobs). It never writes SQL of its own and never repeats a rule the kernel
already checks: a refusal comes back as a kernel `Error`, and
`ConsoleError::from` turns it into a sentence.

### Why maud, and how htmx is pinned

* **Templates: maud 0.28** (`html!`), not askama. Both check templates at
  compile time and escape by default. maud templates are Rust functions
  that return `Html`, so a module crate composes the console's layout and
  parts by calling them; askama reads template files from the crate's own
  `templates/` directory, and sharing a base layout across crates needs
  path configuration in every module. maud escapes `& < > "` in every
  splice (`(value)`); attribute values are always double-quoted. The
  console never uses `PreEscaped` or `Html::from_already_escaped` (the
  invite QR code is an `<img>` with a `data:` URL); keep it that way.
* **htmx 2.0.11**, vendored: `assets/htmx-2.0.11.min.js` is
  `dist/htmx.min.js` from the npm tarball `htmx.org@2.0.11` (integrity
  `sha512-Thx/WtpeOQqSrqBCw/A1cwGJGg4UrVa3+sW0GmrM3p4gJgO89ecH4qtbnyzDDWFvBTqjnIMCgELTNt636dtamA==`),
  SHA-256 `d6fdc75f204e6bdefa99b69bf1e6d4ac69b8a364f77929f45c13476b4000f717`
  (`assets::HTMX_SHA256`, checked by a test). No CDN, no web fonts, no
  request leaves the server. Configuration is in `layout::HTMX_CONFIG`
  (a `<meta name="htmx-config">`): no `eval`, no script tags from
  responses, same-origin requests only, no history cache, and 4xx/5xx
  responses are swapped (they carry a plain-words alert).
* **Upgrading htmx**: download the new tarball
  (`https://registry.npmjs.org/htmx.org/-/htmx.org-X.Y.Z.tgz`), check it
  against the registry's `dist.integrity`, read the release notes for
  config changes, copy `package/dist/htmx.min.js` to
  `assets/htmx-X.Y.Z.min.js`, delete the old file, and update
  `HTMX_VERSION`, `HTMX_SHA256` (`sha256sum`), the `include_bytes!` path
  and this section. The hashed name changes by itself.
* `console.js` is ours and small: it opens `<dialog>`s for confirmations,
  copies invite links, moves focus to the `?done=` notice when a page
  loads and to the message in a part htmx swapped in (found again by its
  id after an `outerHTML` swap), and looks after the regions that refresh
  themselves (below). It also sends a file dropped anywhere on a page to
  that page's `form[data-drop]` (or picked with its file input), and
  closes a `<dialog>` whose htmx form the server refused, so the alert in
  `#flash` is seen. Add behaviour there, never inline: the CSP forbids
  inline scripts, inline styles and `style=` attributes.
* A script only one page needs is a file of its own in `assets/`
  (`label-editor.js`), served with a hashed name like the others
  (`assets::label_editor_url()`), loaded by that page with
  `script src=(...) defer {}`. It reads its data from `data-*`
  attributes (JSON is fine: maud escapes it) and writes its result into
  ordinary form fields, so the server checks the post like any form. It
  may draw on a `<canvas>` and set styles through the CSSOM; the CSP
  only forbids inline code and `style=` in the HTML.
* **Regions that refresh themselves** (`#overview-live`,
  `#printing-live`): `hx-get` + `hx-trigger="every 10s"` +
  `hx-swap="outerHTML"` on a `div` whose id ends in `-live`
  (`console::LIVE_SUFFIX`). Rules: every link, button and `<details>`
  inside has a stable id (htmx puts focus back by id; `console.js` reopens
  `<details>` by id); an action inside one sends its confirmation to
  `#flash` with `layout::flash` (an out-of-band swap), not into the region
  the next refresh replaces; `console.js` skips a refresh while the tab is
  hidden, a dialog in the region is open, or someone is typing in it. The
  gate treats a GET with `HX-Request` and an `HX-Trigger` ending in
  `-live` as a background request: `session::authenticate_quietly`, so it
  never moves the session's idle limit (an open tab still signs out after
  12 hours without use).

### Security model

* **Gate** (`console::gate`, in front of every page and action):
  1. A web-console session from the cookie, nothing else (no bearer
     tokens, no agent sessions). None → `303` to
     `/admin/sign-in?next=<path>` (htmx gets `HX-Redirect`). The sign-in
     page has one button, a link to `/auth/login?return_to=<path>`; when
     Pocket ID is not set up it has no button and says to run
     `thuis admin login-link` on the server. `next` must stay in the
     console: `sign_in::next_path` refuses dot segments (also `%2e`) and
     encoded slashes.
  2. Not the household admin → the plain "This is for the admin" page,
     `403`, with a sign-out button.
  3. POST, PUT, PATCH, DELETE: our `Origin` (or `Referer`) and the CSRF
     token (`csrf::verify`). With an `X-CSRF-Token` header (htmx sends it
     from `hx-headers` on `<body>`) the token is checked and the body is
     passed on unread, whatever its type or size. Without it, only an
     `application/x-www-form-urlencoded` body is read (at most 256 KB,
     else `413`) for its `_csrf` field. Anything else is refused: an
     upload (`multipart/form-data`) must send the header, never a `_csrf`
     part, and its handler sets its own size limit (`DefaultBodyLimit` on
     its route; the returns uploads take 20 MB and a little more). htmx
     sends it: a file form is `hx-post` with
     `hx-encoding="multipart/form-data"`. A refusal is a `403`
     "This page is out of date. Reload it and try again."
  4. A method a console address does not take answers behind the gate
     too: `405` with the console's page ("This page is gone", "Go back"
     to the section), the same headers. Outside the gate (`sign-in`,
     `sign-out`, `assets`) it is a plain `405` page. `router.rs` gives
     the JSON API its problem-JSON `405` before the console is merged.
* **Signing out**: `POST /admin/sign-out` (outside the gate; the account
  page and the 403 page post to it). A live session needs our origin and
  its `_csrf` field, then is revoked; a session that already ended
  (another tab, expired, signed out from the phone) or no cookie just
  clears the cookie. Both end on `/admin/sign-in?done=signed-out`, never
  on an error or JSON.
* **Headers** on every `/admin` response: the CSP
  (`default-src 'none'; script-src 'self'; style-src 'self'; img-src
  'self' data:; connect-src 'self'; form-action 'self'; frame-ancestors
  'none'; base-uri 'none'`, `console::CSP`), `Referrer-Policy:
  same-origin`, `X-Content-Type-Options: nosniff`, and `Cache-Control:
  no-store` on pages (assets: a year, immutable).
* **Words, not codes**: no ids, UUIDs, JSON, HTTP codes, ZPL, SSE, CUPS
  or OIDC on a page. Errors are sentences (`ConsoleError`); a failed htmx
  request swaps an alert into `#flash`; a failed plain post gets a page
  with a "Go back" link to the page the form was on (its `Referer` when
  that is a console page of our origin, else a guess from the action's
  path); a page that does
  not exist gets "This page is gone" with a link to its section.
  Messages written by another program (the print agent, the job runner)
  are mapped to our sentences where we know them
  (`printing::print_error_words`, `system::job_error_words`; the agent's
  `QueueState::refusal` says to change both together); an unknown one is
  shown under a general sentence inside a "Details for troubleshooting"
  `<details>`. Audit actions all have words in `strings::en_action_name`
  (a test scans the kernel for action names, so a new one without words
  fails it).

### Adding a page

1. A handler takes `cx: Console` (and `State<AppState>`, `Path`, `Fields`
   for posts) and returns `ConsoleResult` (`Result<Response,
   ConsoleError>`). `?` works on kernel errors.
2. Read with the kernel's functions and `cx.db()` / `cx.actor()`. Write
   the page with `cx.page(Section::X, title, html! { ... })`: start with
   `layout::page_head`, put each part in a `section.card` with an `h2`,
   and give every list an `layout::empty(title, hint)` for when it is
   empty. Offer only what works: no control the kernel would refuse for
   this record (members of a personal or deleted space, admin for someone
   deactivated, "Remove admin" for the only admin); say why instead.
3. Words go in `strings.rs` (a field on `Strings`, the English in `EN`;
   a `fn` field for words with numbers or names). Times go through
   `layout::ago` / `layout::moment` / `time::*`, never `to_rfc3339`.
4. Forms: `method="post"`, `(cx.csrf_field())` inside, labels on every
   control. After the change, `cx.done(back, "<done-key>", || fragment)`:
   a plain form gets a `303` to `back?done=<key>` (the page shows the
   sentence `Strings::done` gives that key); htmx gets the fragment
   (`hx-post`, `hx-target="#part"`, `hx-swap="outerHTML"`) with a
   `layout::notice` inside. Use `cx.redirect(to)` when the result is
   another page. Anything that cannot be undone, or that takes effect on
   someone else at once (making an admin, disconnecting a computer), goes
   through `layout::confirm` (a real `<dialog>`, labelled by its title and
   described by its text, holding a real POST form).
5. Tables use `table.list` and `data-label` on every `td`; under 40rem
   they become cards. Buttons say what happens ("Deactivate", "Try
   again", "Print test label"); a button repeated down a list also says
   whose it is to screen readers (`layout::named(t.remove, &name)`, or
   `Confirm::whose`), and a row of several controls is a
   `role="group"` labelled by the row's name.
6. Add the route in `console::router`, and tests in
   `crates/api/tests/console.rs`: the admin gets 200, a member gets the
   403 page, signed out goes to sign-in (`every_page_works_for_the_admin`
   and friends list every path), posts without or with a wrong token
   fail, and the action really changes state. `TestDb::web_session`,
   `TestApp::console_get`, `console_post` and `console_post_with` (in
   `crates/testkit/src/areas/console.rs`) give the cookie and token.

### Modules adding pages

A module implements `Module::console()`:

```rust
fn console(&self) -> Option<ConsolePages<AppState>> {
    Some(ConsolePages {
        title: "Returns", // the navigation label
        router: Router::new()
            .route("/", get(returns_page))
            .route("/{id}/close", post(close_case)),
    })
}

async fn returns_page(cx: Console) -> ConsoleResult {
    let cases = returns::list(cx.db(), cx.actor()).await?;
    Ok(cx.page(Section::Module("returns"), "Returns", html! { ... }))
}
```

The console nests the router at `/admin/<key>` behind the same gate and
headers, and adds the title to the navigation in registry order. The
module crate depends on `maud` (workspace) and uses
`thuis_api::console::{Console, Fields, ConsoleResult, Section, layout,
time}`; its words live in its own strings module built the same way as
`console::strings`. It reaches the database only through `cx.db()` (the
admin's `ScopedDb`), like its JSON handlers. It also uses `ConsoleError`,
`all_pages` and `assets`.

* `?done=<key>` words are the module's: `cx.done_key()` reads the key and
  `cx.page_with_flash(section, title, flash, html)` shows the module's
  sentence for it (`cx.page` only knows the console's own keys).
* Module refusals often name API fields ("tracking_number must be ...").
  Map them to the form's words before they reach a page (the returns
  module's `console::plain` does, and falls back to a general sentence
  for anything that still looks technical).
* Ids in addresses come in as `Path<String>` and are parsed by the
  handler, so a bad one is the console's "This page is gone", not
  axum's plain `400`.
* Pictures a page shows (`<img src>`) are routes of the module's router
  too: same gate, `image/png`, their own `Cache-Control`.
* The returns module (`modules/returns/src/console/`) is the worked
  example: a list with an upload that takes dropped files, a case page
  with htmx printing and dialog forms, the frame editor
  (`label-editor.js`), and settings tables. Its tests are in
  `modules/returns/tests/api/console.rs`; the testkit's
  `console_upload` sends a multipart form as htmx does.

### Looking at it

`scripts/dev-seed.sh` builds `thuis_dev_console` (never `thuis_dev`) with
a small household: an admin and two people, an open invite and one that
ran out, two shared spaces with members and a deleted one, devices (the
print computer among them), backup checks with one failing, a failed
background task with the job runner's own message, a printer with labels
(two failed with the print agent's own words), activity, and returns:
two label files (`scripts/fixtures/`) uploaded through the console by a
short-lived `thuis serve` (it needs pdfium; `THUIS_SEED_PORT`, default
18150), one placed and remembered for its shop, a late refund, one partly
paid, one paid, one cancelled and one to drop off tomorrow. Its files go
to `target/dev-files-<database>`.
Its header shows how to serve it and sign in with
`thuis admin login-link`. Check pages at 1280 and 390 pixels wide, light
and dark (`prefers-color-scheme`).
