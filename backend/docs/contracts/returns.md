# returns: return parcels from label to refund (`modules/returns`, package `thuis-returns`)

A **return case** follows one parcel going back to a shop: the label comes
in (a PDF or a screenshot), the person fits the 4 x 6 in frame over it,
prints it on the Zebra, drops the parcel off, and waits for the money. The
server keeps the due dates, reminds at 09:00 Brussels time, and shows the
"money waiting".

Rendering is `thuis-render` ([render.md](render.md)); printing is the
kernel's `printing` area. Read render.md's "Geometry" first: the crop
fields below are exactly its `Crop`.

## Module

* Key `returns`; `ReturnsModule::new(renderer: Arc<dyn thuis_render::Renderer>)`;
  routes under `/api/v1/returns`; migrations 4000-4999.
  `bins/thuis/src/registry.rs` builds the renderer:
  `PdfiumRenderer::new(PdfiumConfig::new(THUIS_PDFIUM_LIBRARY or
  /usr/local/lib/libpdfium.so, WorkerCommand::thuis(current_exe)))`
  (render.md, "Configuration and deployment"; `thuis serve` checks it at
  start-up as the system check `render.pdfium`). Without pdfium, PDF
  labels (import, previews, print) answer 503 "Label printing isn't set up
  on the server."; PNG and JPEG labels and everything else work.
  Tests pass `FakeRenderer` (`thuis-render` with feature `testing` in
  `[dev-dependencies]`).
* Manifest: title "Returns" / "Retouren", icon
  `shippingbox.and.arrow.backward`, order 20, `home_card: true` (the card
  shows `GET /summary`).
* Permissions: `returns.read` ("See returns"), `returns.write` ("Add and
  update returns"), `returns.print` ("Print return labels"). Printing also
  needs the kernel's `printing.print` (checked by `printing::submit`).
  Presets: README (Partner has all four).
* Every call checks the permission and the space role (`authz::require`:
  viewer to read, editor to write and print). Cross-space lists use
  `actor.require_permission` plus row-level security and `ScopeQuery`.
* Job: `returns.reminders`, `0 9 * * *` (Europe/Brussels), as the system.
* Subscription: `printing.job_updated` (name `print_status`), as the
  system.
* Entity kind (migration 4000): `('returns.case', 'returns.cases',
  'returns.read', 'returns.write')`, for the receipt link.

## Personal and Home

A case lives in one space:

* **Personal space**: only its owner (and the admin) sees it.
  `owner_id` is always the space's owner.
* **A shared space** ("Home"): every member with `returns.read` sees it;
  editors with `returns.write` change it. `owner_id` is the person who
  handles the parcel (default: whoever imported it; may be set to another
  member who can see the space).

Cases do not move between spaces in this wave. The summary reports per
space, so the app can show "Mine" and "Home" apart.

## Tables (migrations 4000-4999)

`4000_returns_core.sql`. Every table has the CONVENTIONS columns (`id uuid
PK DEFAULT uuidv7()`, `space_id`, `created_by`, `created_at`, `updated_at`,
`deleted_at`, `version`, `UNIQUE (space_id, id)`), the `touch_versioned`
and `stamp_created_by` triggers, `ENABLE` + `FORCE` row-level security with
`by_space_read` / `by_space_write` through `core.can_access`, and grants to
`thuis_app`. Same-space references are composite foreign keys (`NO ACTION`
unless stated). No sync columns (returns has no read cache in this wave).

### `returns.shops` (per-shop settings, per space)

| Column | Type | Rules |
|---|---|---|
| `name` | `text NOT NULL` | 1-80 after trim |
| `normalized_name` | `text NOT NULL` | lower case, accents folded, spaces collapsed (Rust) |
| `refund_days` | `integer` | NULL (the default, 14) or 1-365 |
| `drop_off_days` | `integer` | NULL (no drop-off deadline) or 1-365: days after `requested_on` |

`shops_name UNIQUE (space_id, normalized_name) WHERE deleted_at IS NULL`.
Shops are created on the fly when a case names a new shop.

### `returns.cases`

| Column | Type | Rules |
|---|---|---|
| `owner_id` | `uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id)` | |
| `title` | `text NOT NULL` | 1-120 ("Blue lamp", "Zalando order") |
| `shop_id` | `uuid` | `FOREIGN KEY (space_id, shop_id) REFERENCES returns.shops (space_id, id)` |
| `order_ref` | `text` | NULL or 1-80 |
| `tracking_number` | `text` | NULL or `^[A-Z0-9]{6,40}$` (upper case, no spaces) |
| `carrier` | `text` | NULL or `IN ('bpost', 'postnl', 'dhl', 'dpd', 'gls', 'ups', 'fedex', 'other')` |
| `status` | `text NOT NULL DEFAULT 'imported'` | `IN ('imported', 'printed', 'dropped_off', 'refunded', 'partly_refunded', 'disputed', 'cancelled')` |
| `requested_on` | `date NOT NULL` | the day the return was requested (default: today in Brussels) |
| `drop_off_by` | `date` | deadline to hand the parcel in |
| `drop_off_by_set` | `boolean NOT NULL DEFAULT false` | a person chose `drop_off_by` (migration 4001; days stored before it that differ from the derived one are marked chosen by 4004); otherwise the server derives it (Due dates) |
| `printed_at` | `timestamptz` | first time a label of this case came out of the printer |
| `dropped_off_on` | `date` | |
| `refund_days` | `integer` | NULL (use the shop's, else 14) or 1-365 |
| `refund_due_on` | `date` | stored, computed by the server (below) |
| `expected_amount_cents` | `bigint` | NULL (unknown) or >= 0 |
| `refunded_amount_cents` | `bigint NOT NULL DEFAULT 0` | >= 0; the sum of refunds received |
| `currency` | `char(3) NOT NULL DEFAULT 'EUR'` | `^[A-Z]{3}$` |
| `refunded_on` | `date` | the last refund's day |
| `disputed_on` | `date` | |
| `cancelled_at` | `timestamptz` | |
| `label_id` | `uuid` | the current label; `FOREIGN KEY (space_id, label_id) REFERENCES returns.labels (space_id, id)` (added after `labels` exists) |
| `notes` | `text` | NULL or at most 2000 |

Checks: `status <> 'dropped_off' OR dropped_off_on IS NOT NULL`; `status
NOT IN ('refunded', 'partly_refunded') OR refunded_on IS NOT NULL`;
`status <> 'disputed' OR disputed_on IS NOT NULL`; `status <> 'cancelled'
OR cancelled_at IS NOT NULL`; `refund_due_on IS NULL OR dropped_off_on IS
NOT NULL`.

Indexes: `cases_by_status (space_id, status) WHERE deleted_at IS NULL`;
`cases_drop_off (drop_off_by) WHERE deleted_at IS NULL AND status IN
('imported', 'printed')`; `cases_refund_due (refund_due_on) WHERE
deleted_at IS NULL AND status IN ('dropped_off', 'partly_refunded')`;
`cases_owner (owner_id)`.

### `returns.labels`

| Column | Type | Rules |
|---|---|---|
| `case_id` | `uuid NOT NULL` | `FOREIGN KEY (space_id, case_id) REFERENCES returns.cases (space_id, id)` |
| `file_id` | `uuid NOT NULL` | the label as imported; `FOREIGN KEY (space_id, file_id) REFERENCES core.files (space_id, id)` |
| `media_type` | `text NOT NULL` | `IN ('application/pdf', 'image/png', 'image/jpeg')` |
| `page_count` | `integer NOT NULL` | 1-20 |
| `pages` | `jsonb NOT NULL` | `[{index, width, height, has_text, source_width_px, source_height_px, signature}]` from `inspect` (crop-space points; `signature` is `thuis_render::template::Signature`) |
| `crop_page_index` | `integer NOT NULL DEFAULT 0` | `0 <= crop_page_index < page_count` |
| `crop_x`, `crop_y`, `crop_width`, `crop_height` | `double precision NOT NULL` | crop space; width and height > 0 (all other rules: `Crop::new`) |
| `crop_rotation` | `smallint NOT NULL DEFAULT 0` | `IN (0, 90, 180, 270)` |
| `crop_source` | `text NOT NULL` | `IN ('suggested', 'template', 'person')` |
| `suggestion_reason` | `text` | NULL or `IN ('whole_page', 'label_outline', 'content_bounds')` |
| `template_id` | `uuid` | `FOREIGN KEY (space_id, template_id) REFERENCES returns.templates (space_id, id) ON DELETE SET NULL (template_id)` |
| `fields` | `jsonb NOT NULL DEFAULT '{}'` | `thuis_render::Fields` as found at import |
| `rendered_file_id` | `uuid` | the last rendered label PNG; `FOREIGN KEY .. core.files .. ON DELETE SET NULL (rendered_file_id)`; NULL = render again |
| `warnings` | `jsonb NOT NULL DEFAULT '[]'` | `[thuis_render::Warning]` of the last render |
| `black_dots` | `integer` | of the last render |

Index `labels_by_case (space_id, case_id)`.

### `returns.templates`

| Column | Type | Rules |
|---|---|---|
| `name` | `text NOT NULL` | 1-80 |
| `shop_id` | `uuid` | `FOREIGN KEY (space_id, shop_id) REFERENCES returns.shops (space_id, id)` |
| `signature` | `jsonb NOT NULL` | `thuis_render::template::Signature` of the page it was made on |
| `crop_x`, `crop_y`, `crop_width`, `crop_height` | `double precision NOT NULL` | |
| `crop_rotation` | `smallint NOT NULL` | `IN (0, 90, 180, 270)` |
| `use_count` | `integer NOT NULL DEFAULT 0` | |
| `last_used_at` | `timestamptz` | |

Index `templates_by_space (space_id, last_used_at DESC NULLS LAST)`.

### `returns.timeline`

What happened to a case, for the case screen. Written only by the server;
no update or delete endpoints.

| Column | Type | Rules |
|---|---|---|
| `case_id` | `uuid NOT NULL` | FK to cases |
| `kind` | `text NOT NULL` | `IN ('imported', 'created', 'label_added', 'crop_changed', 'print_requested', 'printed', 'print_failed', 'dropped_off', 'refunded', 'partly_refunded', 'disputed', 'cancelled', 'reopened', 'edited', 'reminder_sent')` |
| `occurred_at` | `timestamptz NOT NULL DEFAULT now()` | |
| `details` | `jsonb NOT NULL DEFAULT '{}'` | only the keys of `ReturnsTimelineEntry` below; `octet_length(details::text) <= 4096` |

`created_by` is the person, or the system identity for automatic entries.
Index `timeline_by_case (space_id, case_id, occurred_at)`.

### `returns.prints`

One row per print request; maps kernel print jobs to cases.

| Column | Type | Rules |
|---|---|---|
| `case_id`, `label_id` | `uuid NOT NULL` | FKs |
| `print_job_id` | `uuid` | `printing.print_jobs.id`; NULL while submitting |
| `idempotency_key` | `text NOT NULL` | the client's key (1-100 visible ASCII) |
| `copies` | `smallint NOT NULL` | 1-5 |
| `status` | `text NOT NULL DEFAULT 'submitting'` | `IN ('submitting', 'queued', 'sent', 'printed', 'failed', 'expired', 'cancelled')` (the kernel's job states plus `submitting`) |

`prints_key UNIQUE (space_id, created_by, idempotency_key)`; `prints_job
UNIQUE (space_id, print_job_id) WHERE print_job_id IS NOT NULL`; `prints_by_case
(space_id, case_id, created_at DESC)`.

### `returns.reminders_sent`

Makes reminders idempotent per case, kind and day.

| Column | Type | Rules |
|---|---|---|
| `case_id` | `uuid NOT NULL` | FK |
| `kind` | `text NOT NULL` | `IN ('drop_off_due', 'refund_due', 'refund_overdue')` |
| `sent_on` | `date NOT NULL` | the Brussels day |

`UNIQUE (space_id, case_id, kind, sent_on)`.

## States

| Status | Meaning | Open (money waiting)? |
|---|---|---|
| `imported` | the case exists (with or without a label) | yes |
| `printed` | a label of it came out of the printer | yes |
| `dropped_off` | the parcel was handed in | yes |
| `partly_refunded` | money came back, less than expected | yes |
| `disputed` | the person is arguing with the shop | yes |
| `refunded` | all money back (or the amount was never known) | no |
| `cancelled` | not returning after all | no |

**Still to drop off is derived, not stored**: `needs_drop_off = status IN
('imported', 'printed') OR (status IN ('partly_refunded', 'disputed') AND
dropped_off_on IS NULL)`. A shop may refund (part of) the money before the
parcel is handed in; such a case still needs its drop-off (button, the
summary's `to_drop_off`, the drop-off reminder).

**Overdue is derived, not stored**: `overdue = status IN ('dropped_off',
'partly_refunded') AND refund_due_on < today` (Brussels). Responses carry
`overdue` and `days_overdue`; lists filter with `status=overdue`.

### Transitions

| Action | Endpoint | From | To | Who |
|---|---|---|---|---|
| create | `case_import`, `case_create` | | `imported` | `returns.write` |
| printed | (job update) | `imported` | `printed` (sets `printed_at` once; other states unchanged) | the system, when printing reports the job `printed` |
| drop off | `case_drop_off` | `imported`, `printed`; `partly_refunded` or `disputed` while `dropped_off_on` is NULL | `dropped_off` (from `imported`/`printed`); a partly refunded or disputed case keeps its status and gets `dropped_off_on` and `refund_due_on` | `returns.write` |
| refund | `case_refund` | `imported`, `printed`, `dropped_off`, `partly_refunded`, `disputed` | `refunded` when `expected_amount_cents` is NULL or the refunded total reaches it; else `partly_refunded` | `returns.write` |
| dispute | `case_dispute` | `dropped_off`, `partly_refunded` (once dropped off) | `disputed` | `returns.write` |
| cancel | `case_cancel` | every open status | `cancelled` | `returns.write` |
| reopen | `case_reopen` | `cancelled` | `partly_refunded` if anything was refunded, else `dropped_off` if dropped off, else `printed` if printed, else `imported` | `returns.write` |
| reopen | `case_reopen` | `refunded` | `partly_refunded` ("the refund wasn't complete") | `returns.write` |

Any other combination: **409** `conflict` with a plain detail ("This return
is already refunded.") and a `reason` (`returns.already_refunded`,
`returns.already_dropped_off`, `returns.already_disputed`,
`returns.drop_off_first`, `returns.cancelled`, `returns.still_open`,
`returns.not_allowed`). `ReturnsCase.actions` lists what the person
asking may do now: the transitions this table allows when they hold
`returns.write`, and `print` (open, with a label) when they hold
`returns.print` and `printing.print`, both only with an editor or owner
role in the space (the admin always); a viewer gets `[]`. The apps show
those buttons and no others. Every transition writes a timeline entry, an audit
row (`returns.case.<action>`) and an event (`returns.case.<to status>`, or
`.reopened`). A PATCH that changes `expected_amount_cents` on a
`refunded`/`partly_refunded` case moves it between those two by the same
rule.

## Due dates

* **Refund days**: the case's `refund_days`, else its shop's
  `refund_days`, else **14**.
* **Refund due** (`refund_due_on`): NULL until the parcel is dropped off;
  then **the later of `requested_on + refund days` and `dropped_off_on`**.
  This is the EU rule: the shop must refund within 14 days of the return
  request, but may wait until it has proof the goods were sent; a
  per-shop (or per-case) number replaces the 14 for shops that promise
  something else.
* **Drop-off deadline** (`drop_off_by`): set by a person
  (`drop_off_by_set: true`; it then stays until they clear it), else
  derived: `requested_on + drop_off_days` when the shop has
  `drop_off_days`, else NULL (no drop-off reminder). A derived deadline
  moves when the shop is set or changed later, when `requested_on` moves,
  and when the shop's `drop_off_days` change (for its open cases that
  still need the drop-off and were not set by a person, in the shop
  update's transaction, each with a `returns.case.updated` event).
  `clear: ["drop_off_by"]` goes back to the derived day. Only a
  `drop_off_by` in the request sets it: a client that shows the day in an
  edit form sends it only when the person changed it (the console keeps
  the day it showed in `drop_off_by_was` and compares). Days stored before
  migration 4001 that differ from `requested_on + drop_off_days` count as
  chosen (migration 4004), so a later edit never replaces or erases them.
* The server recomputes `refund_due_on` whenever `requested_on`,
  `dropped_off_on`, `refund_days` or the shop changes, and, when a shop's
  `refund_days` changes, for that shop's open cases without their own
  override (one statement, in the shop update's transaction).
* "Today" is always the Europe/Brussels date (`chrono-tz`), from the
  request's or job's `now()`.

## Reminders (`returns.reminders`, 09:00 Brussels)

For today `D` (Brussels), as the system identity:

| Kind | Which open cases | Days |
|---|---|---|
| `returns.drop_off_due` | still to drop off (`needs_drop_off`, above) `AND drop_off_by = D + 1` | the day before the drop-off deadline |
| `returns.refund_due` | `status IN ('dropped_off', 'partly_refunded') AND refund_due_on = D + 1` | the day before the refund is due |
| `returns.refund_overdue` | `status IN ('dropped_off', 'partly_refunded') AND refund_due_on < D AND (D - refund_due_on - 1) % 7 = 0` | the day after it was due, then every 7 days |

The first overdue reminder (one day late) is sent as the notification
kind `returns.refund_due_yesterday` ("· due yesterday"), the later ones as
`returns.refund_overdue` ("· 8 days late"); `reminders_sent.kind` and the
timeline's `reminder_kind` stay `refund_overdue` for both.

* **Recipients**: a case in a personal space: the space's owner. A case in
  a shared space: the person handling it (`owner_id`) and the person who
  added it (`created_by`), each only while active, holding `returns.read`
  and a member with an unexpired membership (or the admin). Not every
  member: a household of four gets one reminder per parcel, not four.
  When neither of the two can be told any more (left, membership ran
  out, disabled, lost `returns.read`), every active member of the space
  with an unexpired membership and `returns.read` (or admin) gets it
  instead, so a shared return is never left unchased.
  `notifications::notify` skips anyone who can no longer see the space or
  is deactivated.
* **Idempotent per case and day**: `INSERT INTO returns.reminders_sent
  (case_id, kind, sent_on) .. ON CONFLICT DO NOTHING`; notify only when
  the insert happened, in the same transaction (one transaction per case),
  with a `reminder_sent` timeline entry. A retry, a catch-up run after
  downtime (the kernel's 6-hour catch-up) or a second process sends
  nothing twice. A missed day is not sent later. When nobody could be
  notified (a personal space whose owner is disabled, a shared space
  without anyone who may read returns), the transaction is rolled back:
  no `reminders_sent` row and no `reminder_sent` entry, so the timeline
  never says a reminder went out that nobody got, and a later run that
  day sends it if someone can get it by then.
* Content: kind, English fallback, loc-args and `data` as in the README
  table (`display` = `"<title> · <shop>"`, or `"<title> · <order
  number>"` when the title is the shop's name; `days_late` = `D -
  refund_due_on`). No amounts on the lock screen.

## Money waiting (`GET /summary`)

Over the cases in scope (`?scope`, default personal + shared), live, in
live spaces (a deleted space's returns leave the summary and the list at
once), open (`imported`, `printed`, `dropped_off`, `partly_refunded`,
`disputed`):

```text
ReturnsSummary {
  totals: [ReturnsMoney { currency, waiting_cents, overdue_cents }],  // per currency
  open_cases, overdue_cases,
  to_drop_off,                 // needs_drop_off (imported, printed, or money came first)
  drop_off_soon,               // of those, drop_off_by <= today + 2
  next_drop_off_by: date|null,
  cases_without_amount,        // open, expected_amount_cents NULL
  spaces: [ReturnsSpaceSummary { space_id, kind: "personal"|"shared",
                                 totals: [ReturnsMoney], open_cases, overdue_cases,
                                 cases_without_amount }]
}
```

`waiting` = `expected_amount_cents - refunded_amount_cents` (at least 0)
for cases with an expected amount; `overdue_cents` the same for overdue
cases.

`?space_id=` counts only that space's open cases, within the scope,
exactly as `GET /cases` filters on it: every figure (`totals`, `open_cases`, `overdue_cases`,
`to_drop_off`, `drop_off_soon`, `next_drop_off_by`,
`cases_without_amount`) then describes that space alone, and `spaces`
holds at most that one entry. A space outside the scope (one the caller
cannot see, one not in the `scope` asked for, such as another person's
personal space for the admin without `scope=all`, or one that does not
exist) is not an error: the list answers an empty page and the summary
all zeros (`totals: []`, `next_drop_off_by: null`, `spaces: []`). A
`space_id` that is not a UUID is 422, as for the list.

## Schemas

```text
ReturnsStatus     "imported" | "printed" | "dropped_off" | "refunded" | "partly_refunded"
                  | "disputed" | "cancelled"
ReturnsCarrier    "bpost" | "postnl" | "dhl" | "dpd" | "gls" | "ups" | "fedex" | "other"
ReturnsShopRef    { id, name }
ReturnsPerson     { id, display_name }                      // "Sara"
ReturnsAction     "drop_off" | "refund" | "dispute" | "cancel" | "reopen" | "print"
ReturnsCase {
  id, space_id, owner_id, owner: ReturnsPerson, title, shop: ReturnsShopRef|null,
  order_ref|null, tracking_number|null, carrier: ReturnsCarrier|null, status: ReturnsStatus,
  actions: [ReturnsAction],            // what the person asking may do now, in this order
                                       // (status, permissions, space role; [] for a viewer)
  needs_drop_off: bool,                // see States
  overdue: bool, days_overdue: int|null,
  requested_on: date, drop_off_by: date|null, drop_off_by_set: bool,
  printed_at|null, dropped_off_on: date|null,
  refund_days: int,                    // effective
  refund_days_override: int|null,      // the case's own
  refund_due_on: date|null,
  expected_amount_cents|null, refunded_amount_cents, waiting_amount_cents|null, currency,
  refunded_on: date|null, disputed_on: date|null, cancelled_at|null,
  label_id|null, receipt_file_id|null, notes|null, last_print: ReturnsPrint|null,
  last_print_current: bool,            // last_print is of the current label, framed as now
  created_by, created_at, updated_at, deleted_at, version
}
ReturnsCaseDetail { case: ReturnsCase, label: ReturnsLabel|null, already_imported: bool }
ReturnsCasePage   { items: [ReturnsCase], next_after: string|null }   // GET /cases; next_after opaque

ReturnsRect       { x, y, width, height }                    // crop-space points
ReturnsCropInput  { page_index, rect: ReturnsRect, rotation: int }   // 0 | 90 | 180 | 270
ReturnsCrop       { page_index, rect: ReturnsRect, rotation: int, scale_percent,
                    source: "suggested"|"template"|"person",
                    suggestion_reason: "whole_page"|"label_outline"|"content_bounds"|null }
ReturnsPage       { index, width, height, has_text, source_width_px|null, source_height_px|null,
                    suggested: ReturnsPageSuggestion|null }   // what Fit snaps to on this page;
                    // null: not looked at on import, ask GET /labels/{id}/pages/{i}/suggestion
ReturnsPageSuggestion { rect: ReturnsRect, rotation: int,
                        reason: "whole_page"|"label_outline"|"content_bounds" }
ReturnsWarning    { kind: ReturnsWarningKind, scale_percent|null, source_pixels|null }
ReturnsWarningKind "smaller_than_actual_size" | "low_resolution" | "extends_beyond_page" | "blank"
ReturnsGuess      { value, confidence }
ReturnsTrackingGuess { number, carrier: ReturnsCarrier|null, confidence }
ReturnsFields     { shop: ReturnsGuess|null, order_ref: ReturnsGuess|null,
                    tracking: ReturnsTrackingGuess|null }
ReturnsLabel {
  id, case_id, space_id, file_id, file_name, media_type, pages: [ReturnsPage],
  crop: ReturnsCrop, warnings: [ReturnsWarning], fields: ReturnsFields,
  template_id|null, rendered: bool,
  shop_has_position: bool,             // the case's shop has a saved position for this page size
  at_shop_position: bool,              // one of the case's shop's live positions placed the frame
                                       // and it has not moved since
  created_at, updated_at, version
}
ReturnsPrintStatus "submitting" | "queued" | "sent" | "printed" | "failed" | "expired" | "cancelled"
ReturnsPrint      { id, case_id, label_id, print_job_id|null, status: ReturnsPrintStatus, copies,
                    created_by, created_at, updated_at }
ReturnsPrintResult { print: ReturnsPrint, printer: PrinterStatus, replayed: bool }  // PrinterStatus: kernel
ReturnsTimelineKind (the `kind` values of the table)
ReturnsTimelineEntry { id, case_id, kind: ReturnsTimelineKind, occurred_at, actor_id,
                       actor: ReturnsPerson|null,       // null for the system (reminders, job updates)
                       from_status: ReturnsStatus|null, to_status: ReturnsStatus|null,
                       amount_cents|null, currency|null, date|null, print_job_id|null,
                       reminder_kind: string|null, note|null }
ReturnsTemplate   { id, space_id, name, shop: ReturnsShopRef|null, page_width, page_height,
                    rect: ReturnsRect, rotation: int, scale_percent, use_count, last_used_at|null,
                    created_by, created_at, updated_at, version }
ReturnsShop       { id, space_id, name, refund_days|null, drop_off_days|null,
                    effective_refund_days, open_cases, created_at, updated_at, version }
```

`rotation` is an integer schema with `enum: [0, 90, 180, 270]` (the
render crate's `Rotation` serialises as degrees). Dates are `YYYY-MM-DD`.

## Endpoints

Base `/api/v1/returns`. Versions, If-Match (428 missing, 412 changed, 404
gone), problem documents, `Page<T>` and `ScopeQuery` exactly as in
inventory.md "API rules".

| Method | Path | Operation id | Needs | Request | Response |
|---|---|---|---|---|---|
| GET | `/cases` | `returns_case_list` | read | `?scope&space_id&status=open\|done\|overdue\|all\|<status>&sort=id\|due&limit&after` (default `open`, `id`; `after` is the previous page's `next_after`, as it came) | 200 `ReturnsCasePage` |
| POST | `/cases/import` | `returns_case_import` | write | raw PDF/PNG/JPEG body, `?space_id&title`, `X-File-Name` | 201 `ReturnsCaseDetail` (200 with `already_imported: true` for the same file) |
| POST | `/cases` | `returns_case_create` | write | `ReturnsCaseCreate` | 201 `ReturnsCaseDetail` |
| GET | `/cases/{case_id}` | `returns_case_get` | read | | 200 `ReturnsCaseDetail` |
| PATCH | `/cases/{case_id}` | `returns_case_update` | write, If-Match | `ReturnsCaseUpdate` | 200 `ReturnsCaseDetail` |
| DELETE | `/cases/{case_id}` | `returns_case_delete` | write, If-Match | | 204 |
| POST | `/cases/{case_id}/restore` | `returns_case_restore` | write, If-Match | | 200 `ReturnsCaseDetail` |
| POST | `/cases/{case_id}/drop-off` | `returns_case_drop_off` | write, If-Match | `ReturnsDropOff {dropped_off_on?: date (today), receipt_file_id?: uuid}` | 200 `ReturnsCaseDetail` |
| POST | `/cases/{case_id}/refund` | `returns_case_refund` | write, If-Match | `ReturnsRefund {amount_cents (> 0), currency?, refunded_on?: date (today)}` | 200 `ReturnsCaseDetail` |
| POST | `/cases/{case_id}/dispute` | `returns_case_dispute` | write, If-Match | `ReturnsDispute {disputed_on?: date, note?}` | 200 `ReturnsCaseDetail` |
| POST | `/cases/{case_id}/cancel` | `returns_case_cancel` | write, If-Match | `ReturnsCancel {note?}` | 200 `ReturnsCaseDetail` |
| POST | `/cases/{case_id}/reopen` | `returns_case_reopen` | write, If-Match | none | 200 `ReturnsCaseDetail` |
| PUT | `/cases/{case_id}/receipt` | `returns_case_receipt_set` | write | `ReturnsReceipt {file_id}` | 200 `ReturnsCaseDetail` |
| DELETE | `/cases/{case_id}/receipt` | `returns_case_receipt_delete` | write | | 204 |
| GET | `/cases/{case_id}/timeline` | `returns_case_timeline` | read | `?limit&after` | 200 `Page<ReturnsTimelineEntry>` (oldest first) |
| POST | `/cases/{case_id}/print` | `returns_case_print` | `returns.print` + `printing.print`, editor | header `Idempotency-Key`; `ReturnsPrintRequest {copies?: 1-5 (1), confirm?: bool (false)}` | 202 `ReturnsPrintResult` |
| GET | `/cases/{case_id}/prints` | `returns_print_list` | read | | 200 `ReturnsPrintList {prints: [ReturnsPrint]}` (newest first, at most 20) |
| GET | `/prints` | `returns_print_find` | read | `?print_job_id=<uuid>` (required) | 200 `ReturnsPrint` (404 when no visible print has that job): how the app gets from a `printing.*` notification (`data.job_id`) to the case |
| POST | `/cases/{case_id}/labels` | `returns_label_create` | write | raw PDF/PNG/JPEG body, `X-File-Name` | 201 `ReturnsLabel` (becomes the case's label) |
| GET | `/labels/{label_id}` | `returns_label_get` | read | | 200 `ReturnsLabel` |
| PUT | `/labels/{label_id}/crop` | `returns_label_crop_set` | write, If-Match (label version) | `ReturnsCropInput` | 200 `ReturnsLabel` |
| GET | `/labels/{label_id}/pages/{page_index}/preview` | `returns_label_page_preview` | read | `?max_px=64..2048` (1200) | 200 `image/png` |
| GET | `/labels/{label_id}/pages/{page_index}/suggestion` | `returns_label_page_suggestion` | read | | 200 `ReturnsPageSuggestion`: where **Fit** puts the frame on that page |
| GET | `/labels/{label_id}/preview` | `returns_label_preview` | read | | 200 `image/png`, 812 x 1218, exactly what prints |
| GET | `/templates` | `returns_template_list` | read | `?scope&space_id&limit&after` | 200 `Page<ReturnsTemplate>` |
| POST | `/templates` | `returns_template_create` | write | `ReturnsTemplateCreate {label_id, name?, shop_name?, replace_shop_positions?: bool (false)}` | 201 `ReturnsTemplate` |
| PATCH | `/templates/{template_id}` | `returns_template_update` | write, If-Match | `ReturnsTemplateUpdate {name?, shop_name?, clear?: ["shop"]}` | 200 `ReturnsTemplate` |
| DELETE | `/templates/{template_id}` | `returns_template_delete` | write, If-Match | | 204 |
| GET | `/shops` | `returns_shop_list` | read | `?scope&space_id&limit&after` | 200 `Page<ReturnsShop>` |
| POST | `/shops` | `returns_shop_create` | write | `ReturnsShopCreate {space_id, name, refund_days?, drop_off_days?}` | 201 `ReturnsShop` |
| PATCH | `/shops/{shop_id}` | `returns_shop_update` | write, If-Match | `ReturnsShopUpdate {name?, refund_days?, drop_off_days?, clear?: ["refund_days" \| "drop_off_days"]}` | 200 `ReturnsShop` |
| DELETE | `/shops/{shop_id}` | `returns_shop_delete` | write, If-Match | | 204 (cases keep their link) |
| GET | `/summary` | `returns_summary_get` | read | `?scope&space_id` (one space of the scope; outside it all zeros, as `/cases` answers an empty page) | 200 `ReturnsSummary` |

```text
ReturnsCaseCreate { space_id, title, shop_name?, order_ref?, tracking_number?, carrier?,
                    requested_on?, drop_off_by?, refund_days?, expected_amount_cents?,
                    currency?, notes?, owner_id? }
ReturnsCaseUpdate { title?, shop_name?, order_ref?, tracking_number?, carrier?, requested_on?,
                    drop_off_by?, refund_days?, expected_amount_cents?, currency?, notes?,
                    owner_id?, dropped_off_on?, refunded_on?, clear?: [ReturnsCaseField] }
ReturnsCaseField  "shop" | "order_ref" | "tracking_number" | "carrier" | "drop_off_by"
                  | "refund_days" | "expected_amount_cents" | "notes"
```

`status` and `sort` are the published enums `ReturnsCaseFilter` and
`ReturnsCaseSort` (components of the OpenAPI document, so the generated
client has them as types).

**`sort=due`** (what the apps' list shows): late refunds first, longest late
first (`refund_due_on`); then open cases by their next due day (the
drop-off deadline while `needs_drop_off`, else `refund_due_on`); then open
cases without a day; then finished cases, last finished first; ties by
id. `sort=id` (the default) is the stable id order sync-like clients page
with.

**Paging** (`ReturnsCasePage`): pass `next_after` back as `after`
unchanged, with the same `sort`; it is opaque. For `sort=id` it is the
last case's id (as `Page<T>` elsewhere). For `sort=due` it is the place in
the order where the page ended (`due.<rank>.<day>.<id>`), not the case:
when the last case of a page changes (dropped off, so a later day;
refunded or cancelled, so out of the `open` list) or goes away before the
next page, the next page still starts right after that place and skips
nothing. A case that changed between pages can show up again at its new
place: keep the newest copy by `id`. An `after` that is not a `next_after`
of this order (a bare id with `sort=due`, a `sort=due` place with
`sort=id`, anything unreadable) is 422 `returns.list_restart`: load the
first page again.

**Templates from the app** ("Remember for Zalando"): `name` defaults to the
shop's name; `replace_shop_positions: true` deletes the shop's other
templates for the same page size in the same transaction (422
`returns.template_needs_shop` when the case has no shop), so a fresh
position always wins over an older one with more uses. The switch as the
console has it: on by default when `!shop_has_position ||
at_shop_position`; on Next with it on, `POST /templates` unless the frame
did not move and `at_shop_position`. A label another shop's position (or
one without a shop) placed has `at_shop_position: false`, so the case's
own shop still gets its position when the frame was right as it came.

PATCH rules: `currency` only while nothing was refunded; `dropped_off_on`
only when the case has one (a correction); `refunded_on` only when it has
one; `owner_id` only in a shared space, to someone who can read it (422
otherwise). `shop_name` finds or creates the shop by normalised name.
`tracking_number` is upper-cased and stripped of spaces.

### Import (`case_import`) and new labels (`label_create`)

1. `authz::require(.., Some("returns.write"), space_id, Access::Write)`
   **before reading the body**.
2. Stage the body into the file store (at most **20 MiB**: 413). The
   sniffed type must be PDF, PNG or JPEG (415 otherwise; HEIC photos of a
   paper label: the app converts to JPEG).
3. **Same file again**: a live label in this space whose file has the same
   SHA-256 and whose case is not deleted: 200 with that case and
   `already_imported: true`; nothing is stored. (A double tap or a second
   share of the same PDF creates nothing.)
4. `Document::new`; `renderer.inspect` (errors: render.md table).
5. **The crop**: the page signatures (`template::signature`) are matched
   against the space's live templates (newest use first); the first page
   with a match takes the template's `rect`/`rotation` (`crop_source:
   "template"`, the template's `use_count` + 1 and `last_used_at`), and
   nothing else is asked of the renderer. Otherwise
   `renderer.suggest_crop` of each of the first 4 pages
   (`SUGGESTED_PAGES`), one at a time. A page the renderer cannot answer
   for (too heavy, damaged, a crashed worker) is skipped and the import
   goes on; after a page that took too long (20 s) the rest are not
   asked, so the upload never waits more than one timeout for them; a
   busy or missing renderer fails the import (503, as the label render
   would). The page that looks most like the label wins, in this order:
   a page that is label-sized itself (short side at most 320 pt, A6 or
   4 × 6 in: `Size::is_label_sized`), a drawn label outline, a tracking
   number in its text, printed content found (content bounds) over
   nothing found (whole page), less text (instructions are sentences, a
   label is an address and codes, or only a picture), then the earlier
   page. So the instructions page shops put first is skipped
   (`"suggested"` with the reason found on the chosen page), or
   `Crop::fit` of page 0 when nothing is found. Every page looked at
   keeps what was found on it (`pages[].suggested`).
   **Fit** (apps and console) snaps to the label found on the page the
   person is on: `pages[i].suggested`, or, when that is null (a page
   after the first 4, a label a saved position placed, a label stored
   before suggestions were kept, a page that could not be looked at),
   `GET /labels/{id}/pages/{i}/suggestion`, which works it out then.
6. **Fields**: `extract_fields` on the chosen page's text (all pages
   joined if nothing is found). At confidence 0.6 or more they fill
   `shop` (found or created), `order_ref`, `tracking_number`, `carrier`
   of a **new** case; a template's shop wins over the text. `fields` keeps
   everything found, for the app to offer.
7. **Render** the label (`renderer.render_label`) **before** opening the
   transaction (no connection held while pdfium works).
8. One transaction: `files::create` for the label file (name from
   `X-File-Name`) and for the rendered PNG (`label.png`), the case (title:
   the `title` parameter, else the shop's name, else the order reference,
   else the file name without extension; `requested_on` today; drop-off
   deadline from the shop), the label (crop, `warnings`, `black_dots`,
   `rendered_file_id`), `cases.label_id`, timeline `imported` (or
   `label_added`), audit, events.

`label_create` does steps 1-8 for an existing case: the new label becomes
`label_id`; earlier labels stay (history).

### Crop (`label_crop_set`) and previews

* `PUT /labels/{id}/crop` with `If-Match`: `Crop::new(page_index, rect,
  rotation)` (422 with its message), `check_page` against the stored page
  size, then render, store the new PNG (the old rendered file row is
  soft-deleted), set `crop_source: "person"`, `template_id` NULL,
  `warnings`, `black_dots`. The response has the warnings the app shows
  under the preview. Timeline `crop_changed`. The frame the label
  already has (same page, rotation and rect) changes nothing: 200 with
  the same version, no render, no timeline entry, and the source (a
  template's) stays.
* `GET /labels/{id}/pages/{i}/preview?max_px=`: `renderer.page_preview`
  of the stored file; `image/png`; `ETag: "<file sha256>-<i>-<max_px>"`,
  `Cache-Control: private, max-age=86400` (a label file never changes).
  The app maps touches to crop space with `png_width / page.width`.
* `GET /labels/{id}/preview`: the stored rendered PNG (rendered again and
  stored when missing); `ETag: "<label version>"`, `Cache-Control:
  private, no-cache`. This 1-bit picture is exactly what prints.
* `GET /labels/{id}/pages/{i}/suggestion`: where Fit puts the frame on
  page `i`: `pages[i].suggested` when the import kept one (no render),
  else `renderer.suggest_crop` of that page now, else (a blank page)
  `Crop::fit` of the page, upright for its shape, reason `whole_page`.
  Always a `ReturnsPageSuggestion` (`rect`, `rotation`, `reason`);
  errors as the page preview's (422 `returns.no_such_page`, the render
  errors). Nothing is stored, so the label's version (the frame's
  `If-Match`) stays; `Cache-Control: private, max-age=86400` (a label
  file never changes). The app snaps to it as it is: frame and turn.
* App words (en / nl): "Print" / "Afdrukken", "Fit" / "Passend",
  "Rotate" / "Draaien", "Actual size" / "Ware grootte", "Print again?" /
  "Opnieuw afdrukken?", warnings as in render.md.

### Print (`case_print`)

Header `Idempotency-Key` (1-100 visible ASCII; one per tap; missing: 422,
as the printing area does). Body `{copies, confirm}`.

1. **Replay**: a `returns.prints` row of this person with this key: if it
   belongs to another case, 422 "This Idempotency-Key was used for another
   print" (`returns.print_key_reused`); otherwise return it (`replayed:
   true`, 202); if it has no `print_job_id` yet (a crash between steps),
   check again that the person may print (`returns.print`, editor), that
   the case is still open (409 `returns.closed`) and that its label is
   still the one of the row (409 `returns.label_changed`), then continue
   at step 3 with it.
2. **Check, in a SERIALIZABLE transaction**: permissions (`returns.print`,
   editor; `printing.print` is checked by the kernel too), the case is
   open (`imported`, `printed`, `dropped_off`, `partly_refunded`,
   `disputed`; else 409 "This return is closed.") and has a label (409 "Add
   a label first.", `returns.no_label`). **Reprint within 10 minutes**: if
   a print of this case's current label was created less than 10 minutes
   ago, is `submitting`, `queued`, `sent` or `printed`, the frame did not
   change since (no `crop_changed` after it), and `confirm` is not true,
   answer **409**:

   ```json
   {"type": "/problems/recently-printed", "title": "Printed recently", "status": 409,
    "detail": "This label was printed 3 minutes ago. Print it again?", "code": "conflict",
    "reason": "returns.recently_printed", "params": {"minutes": "3", "status": "printed"}}
   ```

   When that print has not come out yet (`status` other than `printed`)
   the words are "This label was sent to the printer 3 minutes ago and
   hasn't come out yet. Send it again?": the apps ask "Send it again?",
   not "Print again?". A new label or a moved frame prints without the
   question. `ReturnsCase.last_print_current` says whether `last_print`
   is of the label as it is now.

   (built by the module like identity's 429; the app recognises the
   `type`, asks, and sends again with `confirm: true` and a **new** key.)
   Otherwise insert the `prints` row (`submitting`) and commit. Two
   concurrent taps with different keys: one transaction fails with
   `40001` (503, the app retries) and then gets the 409.
3. **Submit**: the PNG of the current crop (`rendered_file_id`'s bytes,
   rendered first when missing) through `printing::submit(&db, &actor,
   &hub, now, PrintRequest { space_id, printer_id: None, source:
   Source::Image(png), copies, idempotency_key:
   format!("returns:{case_id}:{key}") })`. It runs its own transaction;
   the kernel makes it idempotent per person and key.
4. Record `print_job_id` and the job's status on the row, timeline
   `print_requested`, event `returns.print.queued`, audit
   `returns.case.print_requested`. If submit failed, mark the row `failed`
   (so it never blocks a reprint) and return the kernel's error, with
   its reason (409 `printing.no_printer` when no printer was ever set
   up).
5. Response 202 `{print, printer: printing::status(..), replayed}`: the
   app shows "Printer is off" at once when `printer.ready` is false (the
   job still waits two minutes for it).

**Job updates**: the subscription to `printing.job_updated` (as the
system) finds the `prints` row by `print_job_id` and copies the status
(ignoring updates that would move it backwards) and emits
`returns.print.updated`. On the first `printed`:
the case goes `imported` to `printed` (other states stay), `printed_at` is
set once, timeline `printed`, event `returns.case.printed`. On `failed` or
`expired`: timeline `print_failed`. The person is notified by the printing
area itself ("Label printed", "Not printed"); returns sends nothing.

### Drop-off and receipt

`case_drop_off` sets `dropped_off_on` (default today; not in the future:
422), `status = dropped_off`, recomputes `refund_due_on`. With
`receipt_file_id` (a photo or PDF the app uploaded first with the kernel's
`POST /api/v1/files?space_id=`; same space, image or PDF, else 422) it
links the case to the file: `links::link(tx, &NewLink { from:
("returns.case", case_id), to: ("core.file", file_id), relation:
"receipt" })`, replacing an earlier receipt link. `PUT /receipt` sets or
replaces the link later; `DELETE /receipt` removes the link (the file
stays). Neither takes `If-Match`: a link is replaced, not edited, and the
case row does not change.

**A receipt is made for its return.** The file must be the person's own
upload that nothing uses yet (no live link at either end, no label's
file): it then becomes returns' (`owner_kind "returns.case"`,
`files::adopt`), visible only with `returns.read`. Another member's file,
a label file or a file already in use is refused with 422
`returns.receipt_in_use` and stays exactly as it was (its uploader keeps
it). Sending this case's own receipt again (also after `DELETE /receipt`)
is fine; another case's receipt is refused. So the apps upload a new file
for each receipt, right before `PUT /receipt` or the drop-off.

`receipt_file_id` in the case is the live `receipt` link's file **that
belongs to returns**: a `receipt` link made through the generic
`/api/v1/links` API to a plain upload does not count (and that API never
links or unlinks a file of returns: contracts README, "Links and module
files").

### Refund, dispute, cancel

* `case_refund`: `amount_cents` > 0 is **added** to
  `refunded_amount_cents` (several part payments are fine); `currency`
  must equal the case's (422), except that a case with nothing refunded
  and no expected amount takes the refund's currency; `refunded_on` (default
  today) is stored; the status follows the rule above.
* `case_dispute`: `disputed_on` (default today); an optional `note` (at
  most 500 characters) goes into the timeline entry.
* `case_cancel`: `cancelled_at = now()`; optional `note` in the timeline.

## Reasons (`reason` and `params` of a problem)

Every 4xx and 503 of this module carries a `reason` (contracts README,
"Reasons on problems"); the apps translate the reason and fall back to
`detail`. `params.field` names the field for field errors.

| Reason | Status | Params | When |
|---|---|---|---|
| `returns.title_invalid`, `returns.name_invalid`, `returns.shop_name_invalid` | 422 | `field` | empty or not one line |
| `returns.too_long` | 422 | `field`, `max` | over the field's length |
| `returns.tracking_invalid`, `returns.currency_invalid` | 422 | `field` | not the field's format |
| `returns.amount_negative`, `returns.amount_not_positive`, `returns.amount_too_large` | 422 | `field` | amounts |
| `returns.days_out_of_range` | 422 | `field`, `min`, `max` | refund or drop-off days not 1-365 |
| `returns.day_in_future` | 422 | `field` | a drop-off, refund or dispute day after today |
| `returns.set_and_cleared` | 422 | `field` | a field both given and in `clear` |
| `returns.currency_fixed` | 422 | `field`, `currency` | another currency after money came back |
| `returns.owner_invalid`, `returns.personal_owner`, `returns.owner_admin_only` | 422 | `field` | `owner_id` rules |
| `returns.not_dropped_off`, `returns.not_refunded` | 422 | `field` | correcting a day the case does not have |
| `returns.list_restart` | 422 | `field` (`after`) | `GET /cases` with an `after` that is not a `next_after` of that `sort`: load the first page again |
| `returns.receipt_missing`, `returns.receipt_other_space`, `returns.receipt_type` | 422 | `field` (`file_id` on `PUT /receipt`, `receipt_file_id` on drop-off) | the receipt file |
| `returns.receipt_in_use` | 422 | `field` (as above) | the receipt is not a new upload of the person's own (another member's file, a label file, a file linked to something, another case's receipt) |
| `returns.shop_exists` | 409 | | a shop of that name in the space |
| `returns.shop_changed` | 409 | | a shop of that name appeared and went again while it was being made: try again |
| `returns.template_needs_shop` | 422 | `field` | `replace_shop_positions` without a shop |
| `returns.already_refunded`, `returns.already_dropped_off`, `returns.already_disputed`, `returns.drop_off_first`, `returns.cancelled`, `returns.still_open`, `returns.not_allowed` | 409 | | the state machine |
| `returns.not_deleted` | 409 | | restoring a live case |
| `returns.closed`, `returns.no_label`, `returns.label_changed` | 409 | | printing |
| `returns.print_in_progress` | 503 | | another request with the same `Idempotency-Key` is recording its print: try again (the key then answers with that print) |
| `printing.no_printer` | 409 | | printing, from the kernel: no printer has been set up yet |
| `printing.key_reused` | 409, 422 | | printing, from the kernel (rare: the returns key is per case) |
| `returns.recently_printed` | 409 | `minutes`, `status` | printed (or sent) within 10 minutes |
| `returns.copies` | 422 | `field`, `min`, `max` | copies not 1-5 |
| `returns.print_key`, `returns.print_key_reused` | 422 | | `Idempotency-Key` missing or bad; used for another case |
| `returns.file_empty`, `returns.file_name_invalid`, `returns.upload_interrupted` | 422 | | the upload |
| `returns.file_too_large` | 413 | | over 20 MB |
| `returns.file_type` | 415 | | not PDF, PNG or JPEG |
| `returns.file_encrypted`, `returns.file_unreadable`, `returns.too_many_pages` (`pages`, `max`), `returns.page_too_large`, `returns.no_such_page`, `returns.frame_invalid`, `returns.preview_size` (`min`, `max`) | 422 | | the file or the frame (`page_too_large` also: a picture whose decoding needs more than 256 MiB, refused at import; a page that needs more memory than a render may use) |
| `returns.render_timeout`, `returns.render_busy`, `returns.render_unavailable` | 503 | | the renderer (render.md, Errors) |

Kernel refusals (403 permission, 404, 412, 428, and a 503 for a busy
database) carry no reason yet: the apps use `code`. The printing area's
refusals a print can pass through do (`printing.*`, contracts README,
"Reasons on problems").

## Files

A return's files (the label file, its rendered PNG, a linked receipt) carry
`owner_kind "returns.case"` (kernel migration 1401; files stored earlier
get it from migration 4002, and receipts removed before then that were the
linking person's own unused upload from 4003), so the platform `/files` routes ask for
`returns.read` to list or download them and `returns.write` to rename or
delete them, on top of space access. A member without returns
permissions cannot fetch a label through `/files`.

## Purge

The kernel's 30-day purge deletes soft-deleted cases (and their labels and
prints with them). Migration 4001 (narrowed in 4003) releases their files
on the way: the label file and its rendered PNG (when no other label uses
them) and a file linked to the case as its `receipt` that belongs to
returns (`owner_kind "returns.case"`, no other live link at either end,
no label's file) are soft-deleted then, and the files purge removes them
30 days later. A soft-deleted case keeps everything, for a restore.

## Audit actions and console words

`returns.case.imported`, `.created`, `.updated`, `.deleted`, `.restored`,
`.print_requested`, `.dropped_off`, `.refunded`, `.disputed`, `.cancelled`,
`.reopened`, `.receipt_set`, `.receipt_removed`; `returns.label.added`,
`returns.label.crop_changed`; `returns.template.created`, `.updated`,
`.deleted`; `returns.shop.created`, `.updated`, `.deleted`. Words for each
in `en_action_name` ("Imported a return label", "Marked a return as
refunded", ..); the job `returns.reminders` as "Sending return reminders"
in `en_job_name` (replacing the two placeholder rows).

## Admin console pages

`/admin/returns` (the module's `console()`, CONVENTIONS.md §13), for the
household admin, calling the same functions as the API above:

* **Returns**: money waiting (per currency, the late part, parcels to
  drop off, "from N returns" with the returns without an amount named),
  an upload (drop a file anywhere
  on the page or pick one; into the admin's own space or a shared one;
  the new return opens in the frame editor), and the returns in
  `sort=due` order; filters open, late, done, all, and a space.
* **A return**: the label exactly as it prints, Print (htmx; "Print
  again?" within ten minutes of a print that came out, "Send it again?"
  while it hasn't; a printer or print computer that is off
  says so on the button and the label stays on the return), the money,
  what happened next (dropped off with an optional receipt photo, money
  received, dispute, cancel, reopen, each offered only when the case's
  `actions` has it), the details (shop, order number, amount, tracking with a
  link to the carrier's page, dates, refund days, notes; a drop-off day
  from the shop says so, and is sent only when changed, so saving the form
  keeps it following the shop) and the
  timeline with who did what (names, not ids).
* **Position the label** (`/{id}/label`): the fixed 4 × 6 frame over the
  page picture (`max_px` 1600), everything outside it darkened; drag,
  wheel, pinch, arrow keys and + / − move and zoom the page; Rotate,
  Actual size and the page picker follow `Crop::rotated_clockwise` and
  `Crop::actual_size`; Fit snaps to the label found on the page
  (`pages[].suggested`, else asked once of
  `/admin/returns/labels/{id}/pages/{i}/fit`, the suggestion endpoint's
  frame as `{x, y, width, height, rotation}`), and to `Crop::fit` of the
  page when that fails; the print size turns orange below
  90 % (PDF) or above 100 % (pictures). The frame is posted as
  `page_index`, `x`, `y`, `width`, `height`, `rotation` in this
  contract's crop space and checked by `set_crop`. The switch "Remember
  this position for <shop>" ("Replace the saved position for <shop>" when
  the shop has one) saves a template with `replace_shop_positions`. It
  is on by default when the shop has no position yet, or when the
  shop's own position placed the frame (`at_shop_position`); off when
  the shop has one and the frame came from elsewhere (placed by hand,
  found on the page, or a position of another shop or of none). Next
  with the switch on saves, unless the frame did not move and
  `at_shop_position` (it is the saved position already); saving a frame
  that did not move changes nothing about the label.
* **Shops and positions** (`/shops`): refund and drop-off days per shop
  (empty: the usual), and the saved positions with delete.

## As built

Readings of this contract the code follows (the returns builder's, kept
at integration), where the text above leaves room:

* **Owner of a case.** In a personal space it is always the space's owner
  (the admin may act in anyone's personal space; audited `via_admin`). In
  a shared space `owner_id` must be an active person member with an
  unexpired membership who is admin or holds `returns.read` (else 422).
* **Spaces you are not in.** Importing or creating into a space you are
  not a member of is 403 "you are not a member of this space" (the
  kernel's access check), not 404. Unknown case, label, template or shop
  ids are 404.
* **Template versions** go up when a matching import or label uses the
  template (`use_count`, `last_used_at`), so a stale `If-Match` after
  that is 412.
* **Clock.** `prints.created_at` comes from the app clock, so the 10-minute
  window follows the server's clock (and `FakeClock` in tests).
* **Label preview.** Storing a missing render bumps the label's version.
  The print path renders a missing render but does not store it.
* **Failed submissions** mark the print `failed` and never trigger the
  "print again?" question; the same `Idempotency-Key` may retry and
  resubmit, answered with `replayed: true`.
* **Reopen.** A refunded case reopens to `partly_refunded`; a cancelled one
  goes back to where it was (table above).
* **Reminder recipients.** In a shared space, the case's owner and the
  person who added it (each only with `returns.read` and an unexpired
  membership, or the admin); when neither can be told, every member who
  may read returns there. An earlier build sent every member a copy; the
  one after it sent nobody anything once both had gone, and still wrote
  "Reminder sent" on the timeline.
* **Fixtures** live in `modules/returns/tests/api/common.rs` (one test
  binary, one template database), not in testkit, so testkit does not
  depend on modules.

## Done when (returns builder)

* Migrations pass the catalog test; `.sqlx` regenerated; clippy, fmt and
  `cargo test --workspace -- --test-threads=4` pass.
* HTTP tests with `FakeRenderer` for every endpoint, including: import a
  PDF and an image (crop suggested, fields filled from a configured fake
  page text, warnings), the same file twice (`already_imported`), a
  template match on the next import, crop validation errors, page and
  label previews (PNG sizes), print (202), replay with the same key,
  reprint within 10 minutes (409 with type `/problems/recently-printed`)
  and with `confirm`, two concurrent prints, print without
  `printing.print` (403), the job-update subscription moving the case to
  `printed`.
* **The print path is exact**: `printing::raster::image_to_bitmap(label.png())
  .as_bytes() == label.packed()`, and the ZPL of a queued job is
  `zpl::graphic_label` of those bits.
* State machine table tested both ways (allowed and 409); due-date rule
  with shop and case overrides and late drop-off; overdue flag; summary
  per currency and space.
* Reminders: a fixed `now` at 09:00 Brussels across a DST change; each
  kind on the right day only; weekly overdue cadence; run twice, one
  notification; Home recipients with and without `returns.read`; a
  personal case only to its owner; loc-args as in the README.
* Render errors map as in render.md (`FakeRenderer::failing`).
