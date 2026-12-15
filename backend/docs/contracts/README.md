# Contracts for Phase 2 and 3

Phase 1 (the kernel) is done. This wave adds four pieces, built in parallel
by four builders, each in its own copy of the workspace, then merged into
the main tree:

| Builder | Builds | Contract |
|---|---|---|
| **render** | `crates/render` (package `thuis-render`): PDF and image inspection, page previews, the 812 x 1218 one-bit label, pdfium in a child process | [render.md](render.md) |
| **inventory** | `modules/inventory` (package `thuis-inventory`): places, containers, items, photos, tags, QR labels, search, the read-cache sync, the three imports | [inventory.md](inventory.md) |
| **recognize** | `modules/recognize` (package `thuis-recognize`): photo in, suggested name/category/tags out, through the Anthropic Messages API | [inventory.md](inventory.md#recognition-modulesrecognize), section "Recognition" |
| **returns** | `modules/returns` (package `thuis-returns`): return cases, labels and their crop, printing, drop-off, refunds, reminders, templates, shop settings | [returns.md](returns.md) |

The iPhone app (native SwiftUI, client generated from `/api/openapi.json`)
is ported onto these APIs afterwards. Everything below is shared: when a
builder needs to change it, the change goes through this file first.

Read `CONVENTIONS.md` before anything else; these contracts only add to it.

**Status: built and merged** (render, inventory, recognize, returns, in
that order). Each contract file describes the code as merged; the
builders' amendments are in their own files (inventory.md: unnamed items,
no e-mail lookups, `InventoryImportEntity`, reading the household SQLite
from a copy, rusqlite 0.43; inventory.md "Recognition": accepted
`Content-Type`s, the order of checks; render.md: the worker, the
suggestion rules, the field patterns; returns.md "As built"). The
integration added `PdfiumRenderer::self_check` and the system check
`render.pdfium` (render.md, "Configuration and deployment").

## Module keys, crates, migration ranges

| Key | Crate dir | Package | Rust type | Migrations | Tab order |
|---|---|---|---|---|---|
| `inventory` | `modules/inventory` | `thuis-inventory` | `InventoryModule` (unit struct) | 3000-3999 in `modules/inventory/migrations/` | 10 |
| `returns` | `modules/returns` | `thuis-returns` | `ReturnsModule::new(Arc<dyn thuis_render::Renderer>)` | 4000-4999 in `modules/returns/migrations/` | 20 |
| `recognize` | `modules/recognize` | `thuis-recognize` | `RecognizeModule::new(RecognizeConfig)` | none (5000-5999 reserved if it ever needs a table) | not shown in the apps |
| (crate) | `crates/render` | `thuis-render` | `PdfiumRenderer`, `FakeRenderer` | none | |

Modules depend on `thuis-kernel` and `thuis-api` only (never `thuis-db`,
never `std::env`). `thuis-returns` also depends on `thuis-render`.
`thuis-render` depends on no Thuis crate.

## Permissions and presets

The presets were seeded in migration 1200 with these keys already; nothing
to migrate. The admin passes every check.

| Key | Declared by | Description (console) | Partner | Kid | House-sitter |
|---|---|---|---|---|---|
| `inventory.read` | inventory | See the inventory | yes | yes | yes |
| `inventory.write` | inventory | Change the inventory | yes | yes | no |
| `returns.read` | returns | See returns | yes | no | no |
| `returns.write` | returns | Add and update returns | yes | no | no |
| `returns.print` | returns | Print return labels | yes | no | no |
| `printing.print` | kernel (printing) | (exists) | yes | no | no |

* Every space-scoped call also needs the space role: viewer or better to
  read, editor or owner to write (`authz::require(tx, actor, Some(key),
  space_id, Access::Read | Access::Write)`).
* **Printing a return label needs `returns.print` and `printing.print`**
  (the kernel's `printing::submit` checks the latter itself).
* **Recognition declares no permission**: it requires `inventory.write`
  (whoever may add items may ask for a suggestion). Cost is bounded by the
  per-person and household limits in its contract.

## Kernel change in this wave (the only one)

`Module::manifest` must return an entry, and the registry shows a module
without permissions to everyone, so a module with no tab would appear in
the tab bar. The **recognize** builder adds, in
`crates/kernel/src/module.rs`:

```rust
/// Whether the apps list this module (tab bar, home screen). Default true.
/// A module that only offers an API (recognize) returns false.
fn shows_in_apps(&self) -> bool { true }
```

and makes `ModuleRegistry::manifest` skip modules returning false (plus a
unit test next to `manifest_follows_permissions`). Default method, so no
other module changes. No other builder edits `crates/kernel` or
`crates/api`, except the console words file below.

## Kernel changes after the review (Phase 2 and 3 follow-up)

* **Reasons on problems.** A refusal can carry a machine-readable reason
  next to its English `detail`: `Error::invalid("..").reason("returns.closed")
  .param("max", 80)` (`thuis_kernel::Error::Reasoned`). Problem documents
  gain two optional members:

  ```json
  {"type": "/problems/invalid", "title": "Invalid request", "status": 422,
   "detail": "title must be at most 120 characters", "code": "invalid",
   "reason": "returns.too_long", "params": {"field": "title", "max": "120"}}
  ```

  `reason` is `<module>.<words>`; `params` values are strings (numbers as
  digits). The apps show their own nl/en sentence for a reason they
  know and fall back to `detail` for one they don't. `code` and the
  status are unchanged, so older apps keep working. The returns, recognize
  and inventory reasons are listed in their contracts. The printing
  area's (kernel) reasons, which a return's print passes through too:
  `printing.no_printer` (409, no printer was ever set up),
  `printing.key_reused` (422: the same `Idempotency-Key` for a different
  print; 409: for a print the person can no longer see) and
  `printing.not_cancellable` (409 on cancel, `params.status` where the job
  is at that moment: `sent`, `printed`, `failed`, `expired` or
  `cancelled`; a job still queued past its two minutes says `expired`).
* **Who may see a file.** `core.files.owner_kind` (migration 1401) names
  the entity kind a file belongs to (`"returns.case"`, `"inventory.item"`,
  or NULL for a plain upload); it is set once and never changes. The
  platform files API (`GET/PATCH/DELETE /api/v1/files..`) checks the owner
  kind's module permission (`returns.read` to see a return's label or
  receipt, `returns.write` to rename or delete it; `inventory.*` likewise)
  on top of space access, and lists only files the person may see. A
  file without an owner kind is checked on space access only. `File`
  gains `owner_kind: string|null`. Modules pass `NewFile.owner`, and
  `files::adopt` sets the kind on an upload made for a module's record (a
  drop-off receipt): only the acting person's own live upload, plain or
  already of that kind, with no live links. Another member's file or one
  in use is refused (returns: 422 `returns.receipt_in_use`) and stays as
  it was. Files stored before 1401 get their kind from the modules'
  migrations 3001 (item photos), 4002 (return labels, their pictures,
  linked receipts) and 4003 (receipts removed before then that were made
  for their case).
* **Links and module files.** `POST/GET/DELETE /api/v1/links` treat a
  file with an owner kind as that kind: links of such a file are listed
  only for a person with the owner's read permission (otherwise 404, and
  they are left out of other entities' lists); the API never links or
  unlinks such a file (422 `invalid`, "link or unlink it through that
  module"), so a receipt is set and removed through returns only. A
  `receipt` link made here to a plain upload is not a receipt: returns
  shows only a linked file it owns.

## Kernel changes the iPhone app asked for

* **The identity provider's account page on `/me`** (identity, `me_get`).
  `Me` gains `account_url: string|null`: Pocket ID's account page,
  `<issuer>/settings/account` (`pocket_id::passkey_setup_url`, through
  `Identity::account_url`), where a person adds or removes passkeys. It
  is set for every signed-in person, on every session kind, whenever the
  server signs in through OIDC (`THUIS_OIDC_ISSUER` and the client
  settings), and `null` when it does not. It is the same page newcomers
  get once as `passkey_setup_url` in the `POST /api/v1/auth/token`
  answer, so Account can always offer "Passkeys" (opened in
  ASWebAuthenticationSession). `/me` says nothing about whether the
  person has a passkey. Test: `me_names_the_account_page_when_pocket_id_signs_in`
  (`crates/api/tests/identity.rs`).
* **Money waiting for one space** (returns, `returns_summary_get`):
  `?space_id=`, as on `GET /returns/cases`; see returns.md, "Money
  waiting".

## Event types (SSE and subscriptions)

Every event is emitted with `events::emit` inside the writing transaction,
`.in_space(space_id)`, `.about("<key>.<entity>", id)`. Payloads are small
JSON objects (always `id` and the new `version` of the row; never names,
notes or other content). The apps treat **any** `inventory.*` event as
"sync the inventory" and any `returns.*` event as "refresh what's on
screen"; the payloads only help them skip work.

| Type | Payload |
|---|---|
| `inventory.place.created` / `.updated` / `.deleted` / `.restored` | `{id, version}` |
| `inventory.place.moved` | target space: `{id, version, from_space_id}`; old space: `{id}` |
| `inventory.container.created` / `.updated` / `.deleted` / `.restored` | `{id, version, place_id}` |
| `inventory.container.moved` | as `place.moved`, plus `place_id` in the target space |
| `inventory.item.created` / `.updated` / `.deleted` / `.restored` | `{id, version, container_id}` |
| `inventory.item.moved` | as `place.moved`, plus `container_id` in the target space |
| `inventory.photo.created` / `.updated` / `.deleted` | `{id, version, item_id}` |
| `inventory.tag.created` / `.updated` / `.deleted` | `{id, version}` |
| `inventory.qr.bound` / `inventory.qr.unbound` | `{id, container_id}` |
| `inventory.import.completed` | `{import: "app" \| "household" \| "phone_backup", created, updated}` (row counts) |
| `returns.case.created` / `.updated` / `.deleted` / `.restored` | `{id, version, status}` |
| `returns.case.printed` / `.dropped_off` / `.refunded` / `.partly_refunded` / `.disputed` / `.cancelled` / `.reopened` | `{id, version, status}` |
| `returns.label.created` / `returns.label.crop_changed` | `{id, version, case_id}` |
| `returns.print.queued` / `returns.print.updated` | `{id, case_id, print_job_id, status}` |
| `returns.template.created` / `.updated` / `.deleted` | `{id, version}` |
| `returns.shop.created` / `.updated` / `.deleted` | `{id, version}` |

Kernel events the modules rely on: `space.*` (gained or lost access: the
inventory sync handles it), `printing.job_updated` (returns subscribes to
it, see returns.md).

## Notification kinds (push and in-app)

`kind` is the APNs `title-loc-key` `"<kind>.title"` and `loc-key`
`"<kind>.body"`; the app owns the nl and en strings, the server sends an
English fallback. The app's string table must have both keys for every
kind below.

| Kind | Sent by | When | loc-args | en title / body | nl title / body |
|---|---|---|---|---|---|
| `printing.job_printed` | kernel (exists) | the label came out | none | Label printed / Your label is ready at the printer. | Label afgedrukt / Je label ligt bij de printer. |
| `printing.job_expired` | kernel (exists) | printer or computer off for 2 min | none | Not printed / The printer was off. Print again when it's on. | Niet afgedrukt / De printer stond uit. Druk opnieuw af als hij aan staat. |
| `printing.job_failed` | kernel (exists) | the agent reported failure | none | The label didn't print / Check the printer and try again. | Label niet afgedrukt / Kijk de printer na en probeer opnieuw. |
| `returns.drop_off_due` | returns | 09:00, the day before `drop_off_by` | `[display]` | Drop off by tomorrow / `%1$@` | Morgen afgeven / `%1$@` |
| `returns.refund_due` | returns | 09:00, the day before `refund_due_on` | `[display]` | Refund due tomorrow / `%1$@` | Terugbetaling morgen verwacht / `%1$@` |
| `returns.refund_due_yesterday` | returns | 09:00, the day after `refund_due_on` (the first overdue reminder) | `[display]` | Refund overdue / `%1$@` · due yesterday | Terugbetaling te laat / `%1$@` · gisteren verwacht |
| `returns.refund_overdue` | returns | 09:00, 8, 15, 22, .. days after `refund_due_on` (every 7 days after the first) | `[display, days_late]` | Refund overdue / `%1$@` · `%2$@` days late | Terugbetaling te laat / `%1$@` · `%2$@` dagen te laat |

`display` is `"<case title> · <shop name>"`; the title alone when the
shop is unknown; and when the title is the shop's name (an imported
label is titled after its shop), `"<title> · <order number>"`, or the
title alone without one, never "Zalando · Zalando" (the server builds
it; no words in it). `days_late` is digits, at least 8 (one day late is
`returns.refund_due_yesterday`, so no "1 days late"). The day-after
reminder used to be `returns.refund_overdue` with `days_late` 1: an app
without the `returns.refund_due_yesterday` strings shows the server's
English fallback for it.

**Who gets a reminder.** A case in a personal space: the space's owner.
A case in a shared space: the person handling it (`owner_id`) and the
person who added it (`created_by`), when they are active, may read
returns there (`returns.read`) and are still members with an unexpired
membership, or are the admin. Not every member of the space, unless
neither of those two can be told any more: then every member who may
read returns there. A reminder nobody could get is not recorded (no
"Reminder sent" on the case's timeline). `data` is `{"case_id", "space_id"}` for every returns kind; the
printing kinds carry `{"job_id", "space_id"}` and the app finds the case
through `GET /api/v1/returns/prints?print_job_id=<job_id>` (the print
carries `case_id`); the case's `last_print` and `GET
/api/v1/returns/cases/{id}/prints` show the state on the case screen. "Label printed" and "Printer offline" are the printing
notifications above: returns sends no copy of them.

## Jobs

| Kind | Module | Schedule (Europe/Brussels) | What |
|---|---|---|---|
| `inventory.prune_departures` | inventory | `10 4 * * *` | deletes `inventory.departures` rows older than 30 days |
| `inventory.prune_request_keys` | inventory | `20 4 * * *` | deletes `inventory.request_keys` (item and photo `Idempotency-Key`s) older than 30 days |
| `returns.reminders` | returns | `0 9 * * *` | drop-off and refund reminders (idempotent per case, kind and day) |

All act as the system identity (`acting::system()`).

## Operation ids, schema names, the Swift generator

* In code write `operation_id = "<entity>_<verb>"`; the registry prefixes
  `<key>_`, so the published id is `<key>_<entity>_<verb>`
  (`inventory_item_create`, generated Swift `inventoryItemCreate`). Entity
  singular, verb from: `list`, `get`, `create`, `update`, `delete`,
  `restore`, `move`, or a plain action word (`print`, `drop_off`,
  `refund`, `pull`, `resolve`, `bind`). Each contract lists every id;
  `thuis openapi` fails on duplicates.
* **Every `$ref` in the document resolves**: a query enum used only in
  `IntoParams` (`ReturnsCaseFilter`, `ReturnsCaseSort`) is published as a
  component by the module's router (CONVENTIONS.md §6, "Every `$ref`
  resolves"); `thuis openapi` refuses a `$ref` to nothing.
* **Operations the apps must not call carry `x-thuis-audience`**
  (`agent`, `console`, `browser` or `probe`; CONVENTIONS.md §6). A client
  generator drops every operation that has it, whatever its value; their
  operation ids are unchanged. No module operation has one today.
* **Every schema a module defines starts with the module's name in
  PascalCase** (`InventoryItem`, `ReturnsCase`, `RecognizeSuggestion`):
  all modules share one `components.schemas` namespace and the Swift
  generator turns each into a type of that name. Kernel schemas (`Problem`,
  `Page_*`, `PrinterStatus`, `PrintJob`) are reused, never redefined.
* **No anonymous inline schemas for anything stored or returned more than
  once**: every request and response body, every nested object and every
  enum is a named `ToSchema` type. Enums are lowercase snake strings
  (`"dropped_off"`). Generic pages use the kernel's `Page<T>`.
* Tagged unions (`oneOf` with a discriminator) are avoided: a "kind" enum
  plus optional fields is easier in Swift (see `ReturnsWarning`).
* Optional fields are always present in responses, as `null` when empty.
  Requests omit what they do not change; to clear a nullable field, PATCH
  bodies take `clear: [field names]` (no `null`-versus-absent tricks,
  which Swift cannot express). An empty string for an optional text field
  also clears it.
* Times are RFC 3339 UTC (`created_at`); calendar days are `YYYY-MM-DD`
  (`chrono::NaiveDate`, format `date`) and are Europe/Brussels days. Money is
  `*_amount_cents` (integer) plus `currency` (ISO 4217, upper case).
* Binary responses (`image/png`) are declared with
  `content_type = "image/png"` and a `Vec<u8>` body; binary requests (raw
  uploads) with `request_body(content = Vec<u8>, content_type =
  "application/octet-stream")`, the real type in `Content-Type`.
* Every list, get, create and update response carries `ETag: "<version>"`
  where there is one row; PATCH, PUT and DELETE of a versioned row take
  `If-Match` (each contract names its few exceptions and why).

## Shared files each builder touches

| File | Who | What |
|---|---|---|
| `Cargo.toml` (root) `members` | inventory, returns, recognize | add `"modules/*"` (identical line in all three; keep one on merge) |
| `Cargo.toml` (root) `[workspace.dependencies]` | all | `thuis-render` is already there. Add `thuis-inventory`, `thuis-returns`, `thuis-recognize` path entries for your own crate, and any new external crate (inventory: `rusqlite` with `bundled`, `unicode-normalization`, which returns uses too; render: `landlock`, `pdfium-render`, `rxing` for tests; recognize: none). Sorted, one line each. |
| `Cargo.lock` | all | regenerate on conflict |
| `bins/thuis/Cargo.toml` | inventory, returns, recognize, render | your crate as a dependency |
| `bins/thuis/src/registry.rs` | inventory, returns, recognize | one `.register(...)` line each, in the order inventory, returns, recognize; module configuration from the environment is built here, only for `serve` (`for_serving`); `modules()` reads no environment |
| `bins/thuis/src/main.rs` | render | the hidden `render-worker` subcommand |
| `bins/thuis/src/admin.rs` | inventory | one `Inventory(InventoryCommand)` variant (`thuis admin inventory import-household`, `import-r2-backup`) and its match arm; logic in the module crate |
| `crates/kernel/src/module.rs` | recognize | `shows_in_apps` (above) |
| `crates/api/src/console/strings.rs` | inventory, returns | words for every audit action (`en_action_name`) and job kind (`en_job_name`) the module writes; returns replaces the placeholders `returns.print_label` and `returns.remind_refunds` with `returns.reminders` ("Sending return reminders") |
| `crates/db/tests/catalog.rs` | inventory, returns | add the module's migration set to the plan |
| `CONVENTIONS.md` | all | a row in the AREA MAP and the module's notes; inventory, returns and recognize add their module row, render its crate row |
| `README.md` (backend) | all | one paragraph each |
| `deploy/docker/Dockerfile` | render | copy pinned `libpdfium.so` into the runtime stage (the marked place) |
| `deploy/truenas/compose.yaml`, `.env.example`, `make-secrets.sh`, `deploy/README.md` | recognize, render | `THUIS_ANTHROPIC_API_KEY_FILE` secret (an empty file means "off"), `THUIS_RECOGNIZE_MODEL`, `THUIS_PDFIUM_LIBRARY` |

`.sqlx/` is regenerated per builder (`scripts/sqlx-prepare.sh`); each query
is its own file, so the merge is mechanical.

## Environment variables (read only in `bins/thuis`)

| Variable | Default | For |
|---|---|---|
| `THUIS_PDFIUM_LIBRARY` | `/usr/local/lib/libpdfium.so` | the render worker; a missing file does not stop `serve` (PDF labels answer 503, the system check `render.pdfium` says why) |
| `THUIS_ANTHROPIC_API_KEY_FILE` | unset: recognition off | absolute path; empty file also means off; never logged |
| `THUIS_RECOGNIZE_MODEL` | `claude-haiku-5-5` | the model id sent to the Messages API |
| `THUIS_ANTHROPIC_BASE_URL` | `https://api.anthropic.com` | tests point it at a local mock; `https` required except for `127.0.0.1`/`localhost` |

Set but unusable (a key file that cannot be read, a relative path, a bad
URL) stops `thuis serve` at start with a message naming the variable.
`thuis migrate`, `verify` and `openapi` never need them.

## Coordination points

1. **render and returns** meet at the `thuis-render` API: the types, the
   trait, the geometry, `LabelBitmap`, `FakeRenderer` and the production
   `PdfiumRenderer` (sandboxed worker process, all implemented). Returns'
   tests use `FakeRenderer`; production gets `PdfiumRenderer` from
   `bins/thuis/src/registry.rs`. Render only added public items (render.md
   lists them); a change to a public item needs both sides.
2. **returns and printing**: returns prints with
   `printing::Source::Image(label.png().to_vec())`; the PNG decodes to the
   exact dots (test in returns: `raster::image_to_bitmap(&png)` equals
   `label.packed()`). No kernel change.
3. **inventory and recognize**: none beyond the permission key
   `inventory.write`.
4. **inventory and returns**: inventory registers the entity kinds
   `inventory.item` and `inventory.container` so a return case may later
   be linked to the item that goes back (relation `returning`); returns
   registers `returns.case`. Neither needs the other at build time.
5. **The kernel change** (`shows_in_apps`) is recognize's; the other
   modules use the default.
6. **Merge order**: render, inventory, recognize, returns. Returns last
   because it depends on render's crate and on the console strings edits.
