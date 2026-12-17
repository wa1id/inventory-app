# returns: return labels to print, and the refund still to come (`modules/returns`, package `thuis-returns`)

A **return** is a label to print, an optional note, an optional refund
amount and a "refund received" mark the person sets and can undo. The
label comes in (a PDF or a screenshot), the person fits the 4 x 6 in frame
over it and prints it on the Zebra. Printing is returning: there are no
statuses, deadlines, reminders, receipts, shops or history.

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
* No job (the reminders job went with migration 4005).
* Subscription: `printing.job_updated` (name `print_status`), as the
  system.
* Entity kind (migration 4000): `('returns.case', 'returns.cases',
  'returns.read', 'returns.write')`, for links to a case (the receipts
  linked before migration 4005, and links made through `/api/v1/links`).

## Personal and Home

A case lives in one space:

* **Personal space**: only its owner (and the admin) sees it.
* **A shared space** ("Home"): every member with `returns.read` sees it;
  editors with `returns.write` change it.

A case has no owner or handler of its own (`created_by` says who imported
it). Cases do not move between spaces.

## Tables (migrations 4000-4999)

`4000_returns_core.sql`. Every table has the CONVENTIONS columns (`id uuid
PK DEFAULT uuidv7()`, `space_id`, `created_by`, `created_at`, `updated_at`,
`deleted_at`, `version`, `UNIQUE (space_id, id)`), the `touch_versioned`
and `stamp_created_by` triggers, `ENABLE` + `FORCE` row-level security with
`by_space_read` / `by_space_write` through `core.can_access`, and grants to
`thuis_app`. Same-space references are composite foreign keys (`NO ACTION`
unless stated). No sync columns (returns has no read cache in this wave).

### `returns.cases`

| Column | Type | Rules |
|---|---|---|
| `title` | `text NOT NULL` | 1-120, one line: the name the import gave (Import, below). Never changed afterwards |
| `notes` | `text` | NULL or at most 2000 characters, line breaks allowed: the person's note. Its first line names the return |
| `expected_amount_cents` | `bigint` | NULL (not filled in) or >= 0: the refund the person expects |
| `currency` | `char(3) NOT NULL DEFAULT 'EUR'` | `^[A-Z]{3}$`; every case the server makes now is `EUR` |
| `refund_received_on` | `date` | the Brussels day the person marked the refund as received; NULL: still waiting (was `refunded_on`, 4005) |
| `printed_at` | `timestamptz` | the first time a label of this case came out of the printer |
| `label_id` | `uuid` | the current label; `FOREIGN KEY (space_id, label_id) REFERENCES returns.labels (space_id, id)` |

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
| `rendered_file_id` | `uuid` | the last rendered label PNG; `FOREIGN KEY .. core.files .. ON DELETE SET NULL (rendered_file_id)`; NULL = render again |
| `warnings` | `jsonb NOT NULL DEFAULT '[]'` | `[thuis_render::Warning]` of the last render |
| `black_dots` | `integer` | of the last render |
| `framed_at` | `timestamptz` | when a person last moved the frame (4005); NULL: as imported. A print made before it is of another frame |

Index `labels_by_case (space_id, case_id)`.

### `returns.templates` (saved positions)

| Column | Type | Rules |
|---|---|---|
| `name` | `text NOT NULL` | 1-80, one line |
| `signature` | `jsonb NOT NULL` | `thuis_render::template::Signature` of the page it was made on |
| `crop_x`, `crop_y`, `crop_width`, `crop_height` | `double precision NOT NULL` | |
| `crop_rotation` | `smallint NOT NULL` | `IN (0, 90, 180, 270)` |
| `use_count` | `integer NOT NULL DEFAULT 0` | |
| `last_used_at` | `timestamptz` | |

Index `templates_by_space (space_id, last_used_at DESC NULLS LAST)`. A
template matches by the page alone (its signature); it has no shop.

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

Dropped by migration 4005: `returns.shops`, `returns.timeline`,
`returns.reminders_sent` (see As built).

## The note and the refund

* **Note** (`notes`): free text, at most 2000 characters (Unicode scalar
  values, as `char_length`), trimmed at both ends, line breaks allowed
  inside; empty after trimming means cleared. It does not replace `title`;
  both are stored.
* **The name of a return** (lists, the case's title in the apps and the
  console, the default name of a saved position): the first line of
  `notes` that is not blank, trimmed; when there is none, `title`
  (`rules::display_name`).
* **Refund amount** (`expected_amount_cents`): integer cents, >= 0,
  optional, in the case's `currency`. 0 is an amount.
* **Refund received**: `PATCH {"refund_received": true}` sets
  `refund_received_on` to today in Europe/Brussels when it is NULL (an
  existing day stays); `false` sets it to NULL. It has no other effect:
  it does not block printing, editing or deleting.
* **A PATCH that changes something**: the version goes up by 1 and
  `updated_at` changes; audit `returns.case.updated` with the changed
  field names in the order `notes`, `expected_amount_cents`,
  `refund_received`; event `returns.case.updated` `{id, version}`; 200
  with `ReturnsCaseDetail` and `ETag`.
* **A PATCH that changes nothing** (`{}`, or the same values): no write,
  no audit, no event; 200 with the same version.

## Summary (`GET /summary`)

The same `scope` and `space_id` rules as the list; a `space_id` outside
the scope answers all zeros. Needs `returns.read`.

```sql
SELECT c.currency,
       count(*)                                AS cases,
       count(c.expected_amount_cents)          AS with_amount,
       coalesce(sum(c.expected_amount_cents), 0)::bigint AS waiting_cents
  FROM returns.cases c
  JOIN core.spaces s ON s.id = c.space_id AND s.deleted_at IS NULL
 WHERE c.deleted_at IS NULL
   AND c.refund_received_on IS NULL
   AND core.space_in_scope(c.space_id, $1)
   AND ($2::uuid IS NULL OR c.space_id = $2)
 GROUP BY c.currency
 ORDER BY c.currency
```

`waiting_cases` is the sum of `cases`; `cases_without_amount` the sum of
`cases - with_amount`; `totals` one `{currency, waiting_cents}` per group
with `with_amount > 0`, by currency. With nothing waiting:
`{"totals": [], "waiting_cases": 0, "cases_without_amount": 0}`.

## Schemas

```text
ReturnsAction     "edit" | "print"                         // in this order
ReturnsCase {
  id, space_id, title, notes|null, expected_amount_cents|null, currency,
  refund_received_on: date|null, printed_at|null, label_id|null,
  last_print: ReturnsPrint|null,
  last_print_current: bool,            // last_print is of the current label and frame:
                                       // same label_id, and framed_at NULL or <= its created_at
  actions: [ReturnsAction],            // what the person asking may do
  created_by, created_at, updated_at, deleted_at, version
}
ReturnsCaseDetail { case: ReturnsCase, label: ReturnsLabel|null, already_imported: bool }
ReturnsCasePage   { items: [ReturnsCase], next_after: string|null }
ReturnsCaseFilter "waiting" | "all"                         // published in QuerySchemas
ReturnsCaseUpdate { notes?, expected_amount_cents?, refund_received?: bool,
                    clear?: [ReturnsCaseField] }          // deny_unknown_fields
ReturnsCaseField  "notes" | "expected_amount_cents"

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
ReturnsLabel {
  id, case_id, space_id, file_id, file_name, media_type, pages: [ReturnsPage],
  crop: ReturnsCrop, warnings: [ReturnsWarning], template_id|null,
  has_saved_position: bool,            // a live saved position of the space matches the page
                                       // the frame is on (always true when at_saved_position)
  at_saved_position: bool,             // a saved position placed the frame, it has not moved
                                       // since, and that position is live
  rendered: bool, created_at, updated_at, version
}
ReturnsPrintStatus "submitting" | "queued" | "sent" | "printed" | "failed" | "expired" | "cancelled"
ReturnsPrint      { id, case_id, label_id, print_job_id|null, status: ReturnsPrintStatus, copies,
                    created_by, created_at, updated_at }
ReturnsPrintResult { print: ReturnsPrint, printer: PrinterStatus, replayed: bool }  // PrinterStatus: kernel
ReturnsTemplate   { id, space_id, name, page_width, page_height, rect: ReturnsRect, rotation: int,
                    scale_percent, use_count, last_used_at|null,
                    created_by, created_at, updated_at, version }
ReturnsTemplateCreate { label_id, name?: string 1-80 }
ReturnsMoney      { currency, waiting_cents }
ReturnsSummary    { totals: [ReturnsMoney], waiting_cases, cases_without_amount }
```

`rotation` is an integer schema with `enum: [0, 90, 180, 270]` (the
render crate's `Rotation` serialises as degrees). Dates are `YYYY-MM-DD`.

**`actions`**: `edit` when the person asking has `returns.write` and may
write the case's space (the note, the amount, the refund mark, new labels,
the frame, saved positions, delete and restore); `print` when they have
`returns.print` and `printing.print` and may write the space, and the case
has a label. A viewer gets `[]`.

**`has_saved_position` and `at_saved_position`** are computed in Rust:
`at_saved_position` is `crop.source == "template"`, `template_id` set and
that template live. When it is false, `has_saved_position` asks
`template::best_match` of the page the frame is on (its stored signature)
against the same candidates the import uses (the space's live templates,
at most 200, newest use first, threshold 0.6). A page without words (a
picture) never matches.

## Endpoints

Base `/api/v1/returns`. Versions, If-Match (428 missing, 412 changed, 404
gone), problem documents and `ScopeQuery` exactly as in inventory.md "API
rules".

| Method | Path | Operation id | Needs | Request | Response |
|---|---|---|---|---|---|
| GET | `/cases` | `returns_case_list` | read | `?filter=waiting\|all&scope&space_id&limit&after` | 200 `ReturnsCasePage` |
| POST | `/cases/import` | `returns_case_import` | write | raw PDF/PNG/JPEG body, `?space_id&title`, `X-File-Name` | 201 `ReturnsCaseDetail` (200 with `already_imported: true` for the same file) |
| GET | `/cases/{case_id}` | `returns_case_get` | read | | 200 `ReturnsCaseDetail` |
| PATCH | `/cases/{case_id}` | `returns_case_update` | write, If-Match | `ReturnsCaseUpdate` | 200 `ReturnsCaseDetail` |
| DELETE | `/cases/{case_id}` | `returns_case_delete` | write, If-Match | | 204 |
| POST | `/cases/{case_id}/restore` | `returns_case_restore` | write, If-Match | | 200 `ReturnsCaseDetail` |
| POST | `/cases/{case_id}/labels` | `returns_label_create` | write | raw PDF/PNG/JPEG body, `X-File-Name` | 201 `ReturnsLabel` (becomes the case's label) |
| POST | `/cases/{case_id}/print` | `returns_case_print` | `returns.print` + `printing.print`, editor | header `Idempotency-Key`; `ReturnsPrintRequest {copies?: 1-5 (1), confirm?: bool (false)}` | 202 `ReturnsPrintResult` |
| GET | `/cases/{case_id}/prints` | `returns_print_list` | read | | 200 `ReturnsPrintList {prints: [ReturnsPrint]}` (newest first, at most 20) |
| GET | `/prints` | `returns_print_find` | read | `?print_job_id=<uuid>` (required) | 200 `ReturnsPrint` (404 when no visible print has that job): how the app gets from a `printing.*` notification (`data.job_id`) to the case |
| GET | `/labels/{label_id}` | `returns_label_get` | read | | 200 `ReturnsLabel` |
| PUT | `/labels/{label_id}/crop` | `returns_label_crop_set` | write, If-Match (label version) | `ReturnsCropInput` | 200 `ReturnsLabel` |
| GET | `/labels/{label_id}/pages/{page_index}/preview` | `returns_label_page_preview` | read | `?max_px=64..2048` (1200) | 200 `image/png` |
| GET | `/labels/{label_id}/pages/{page_index}/suggestion` | `returns_label_page_suggestion` | read | | 200 `ReturnsPageSuggestion`: where **Fit** puts the frame on that page |
| GET | `/labels/{label_id}/preview` | `returns_label_preview` | read | | 200 `image/png`, 812 x 1218, exactly what prints |
| POST | `/templates` | `returns_template_create` | write | `ReturnsTemplateCreate` | 201 `ReturnsTemplate` |
| GET | `/summary` | `returns_summary_get` | read | `?scope&space_id` | 200 `ReturnsSummary` |

Removed by 4005, gone from the router and the OpenAPI document:
`POST /cases`, `POST /cases/{id}/drop-off`, `/refund`, `/dispute`,
`/cancel`, `/reopen`, `PUT` and `DELETE /cases/{id}/receipt`,
`GET /cases/{id}/timeline`, `GET /templates`, `PATCH` and `DELETE
/templates/{id}`, and every `/shops` route. They answer 404, or 405 where
the path still serves another method (`POST /cases`, `GET /templates`).
The console lists and deletes saved positions through the Rust functions
`templates::list_templates` and `templates::delete_template`.

### The list (`GET /cases`)

* `filter=waiting`: `refund_received_on IS NULL`; `filter=all` (the
  default): every case. Both show only live cases of live spaces in scope
  (`core.space_in_scope`, and `space_id` when given).
* Newest first: `ORDER BY id DESC` (ids are `uuidv7`, so creation order).
  No other order exists.
* `limit` 1-200 (50). `next_after` is the last item's id, or null on the
  last page; the next page is `id < after`. An `after` that is not a UUID
  (for example a due-order place an older app kept) is 422
  `returns.list_restart` `{field: "after"}`: load the first page again.
* List items are the same `ReturnsCase` as the detail (`store::case_rows`
  serves both).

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
6. **The name** of a new case (`title`), in this order: the `title`
   parameter (1-120 characters on one line, else 422
   `returns.title_invalid`; only spaces counts as none); the shop name the
   label's text gives with confidence 0.6 or more (`extract_fields`, used
   only as the name and kept nowhere else); the file name without its
   extension, cut to 120 characters; "Return", or "Retour" when the
   person's language is Dutch.
7. **Render** the label (`renderer.render_label`) **before** opening the
   transaction (no connection held while pdfium works).
8. One transaction: `files::create` for the label file (name from
   `X-File-Name`) and for the rendered PNG (`label.png`), the case
   (`INSERT INTO returns.cases (space_id, title)`; the rest from the
   defaults), the label (crop, `warnings`, `black_dots`,
   `rendered_file_id`), `cases.label_id`, audit `returns.case.imported`
   (or `returns.label.added`), events (`returns.case.created` `{id,
   version}`).

`label_create` does steps 1-5, 7 and 8 for an existing case: the new
label becomes `label_id`; earlier labels stay.

### Crop (`label_crop_set`) and previews

* `PUT /labels/{id}/crop` with `If-Match`: `Crop::new(page_index, rect,
  rotation)` (422 with its message), `check_page` against the stored page
  size, then render, store the new PNG (the old rendered file row is
  soft-deleted), set `crop_source: "person"`, `template_id` NULL,
  `warnings`, `black_dots` and `framed_at` (the request's clock). The
  response has the warnings the app shows under the preview. The frame
  the label already has (same page, rotation and rect) changes nothing:
  200 with the same version, no render, `framed_at` untouched, and the
  source (a template's) stays.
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
   check again that the person may print (`returns.print`, editor) and
   that the case's label is still the one of the row (409
   `returns.label_changed`), then continue at step 3 with it.
2. **Check, in a SERIALIZABLE transaction**: permissions (`returns.print`,
   editor; `printing.print` is checked by the kernel too) and a label (409
   "Add a label first.", `returns.no_label`). There is no other gate: a
   return whose refund came prints too. **Reprint within 10 minutes**: if
   a print of this case's current label was created less than 10 minutes
   ago, is `submitting`, `queued`, `sent` or `printed`, the frame has not
   moved since (`labels.framed_at IS NULL OR framed_at <=
   prints.created_at`), and `confirm` is not true, answer **409**:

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
4. Record `print_job_id` and the job's status on the row, event
   `returns.print.queued`, audit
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
`returns.print.updated`. On the first `printed` of the case,
`printed_at` is set (`UPDATE .. WHERE printed_at IS NULL`) and
`returns.case.printed` `{id, version}` is emitted. On `failed` or
`expired` only the print's status changes. The person is notified by the
printing area itself ("Label printed", "Not printed"); returns sends
nothing.

### Saved positions (`POST /templates`)

Body `{label_id, name?}`; write access to the label's space.

* `name`: 1-80 characters on one line, else 422 `returns.name_invalid`.
  The default is the return's name (the note's first line, else `title`),
  cut to 80 characters and trimmed.
* In the same transaction, every live template of the space whose
  signature scores at least `template::MATCH_THRESHOLD` (0.6) against the
  new one (`template::score`) is soft-deleted (audit and event
  `returns.template.deleted` for each), then the new one is inserted
  (`returns.template.created`). A fresh position therefore always wins
  over older ones for that layout, whatever their uses.
* A page without words (a picture) never matches, so nothing is replaced.
  The apps and the console do not offer the switch then.
* The switch, as the console and the app have it: offered when a page of
  the label has text; on by default when `!has_saved_position ||
  at_saved_position`; on Next with it on, `POST /templates` unless the
  frame did not move and `at_saved_position` (it is the saved position
  already).

## Reasons (`reason` and `params` of a problem)

Every 4xx and 503 of this module carries a `reason` (contracts README,
"Reasons on problems"); the apps translate the reason and fall back to
`detail`. `params.field` names the field for field errors.

| Reason | Status | Params | When |
|---|---|---|---|
| `returns.title_invalid` | 422 | `field`, `max` | the import's `title` not 1-120 characters on one line |
| `returns.name_invalid` | 422 | `field`, `max` | a saved position's name not 1-80 characters on one line |
| `returns.too_long` | 422 | `field`, `max` | `notes` over 2000 characters |
| `returns.amount_negative` | 422 | `field` | `expected_amount_cents` below 0 |
| `returns.set_and_cleared` | 422 | `field` | a field both given and in `clear` |
| `returns.list_restart` | 422 | `field` (`after`) | `GET /cases` with an `after` that is not a UUID: load the first page again |
| `returns.not_deleted` | 409 | | restoring a live case |
| `returns.no_label`, `returns.label_changed` | 409 | | printing |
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

A return's files (the label file, its rendered PNG, and a receipt linked
before migration 4005) carry `owner_kind "returns.case"` (kernel migration
1401; files stored earlier get it from migration 4002, and receipts removed
before then that were the linking person's own unused upload from 4003),
so the platform `/files` routes ask for `returns.read` to list or download
them and `returns.write` to rename or delete them, on top of space access.
A member without returns permissions cannot fetch a label through
`/files`. No new receipts are made.

## Purge

The kernel's 30-day purge deletes soft-deleted cases (and their labels and
prints with them). Migration 4001 (narrowed in 4003) releases their files
on the way: the label file and its rendered PNG (when no other label uses
them) and a file linked to the case as its `receipt` that belongs to
returns (`owner_kind "returns.case"`, no other live link at either end,
no label's file) are soft-deleted then, and the files purge removes them
30 days later. A soft-deleted case keeps everything, for a restore.

## Events, audit actions and console words

Events (SSE): `returns.case.created`, `.updated`, `.printed`, `.deleted`,
`.restored`, each with `{id, version}`; `returns.label.created`,
`returns.label.crop_changed`; `returns.print.queued`,
`returns.print.updated`; `returns.template.created`, `.deleted`.

Audit actions written: `returns.case.imported`, `.updated`, `.deleted`,
`.restored`, `.print_requested`; `returns.label.added`, `.crop_changed`;
`returns.template.created`, `.deleted`. The console's `en_action_name`
keeps the words of every earlier returns action too, so older audit rows
still read as words.

## Admin console pages

`/admin/returns` (the module's `console()`, CONVENTIONS.md §13), for the
household admin, calling the same functions as the API above:

* **Returns** ("Return labels to print, and the refunds still to come."):
  the money waiting (per currency, "from N returns", the returns without
  an amount named apart; a chosen space shows its own), an upload (drop a
  file anywhere on the page or pick one; into the admin's own space or a
  shared one; the new return opens in the frame editor), and the returns
  newest first: "Waiting for a refund" (the default) or "All", and a space.
  Columns: Return (its name, with the import's name under it when a note
  names it), Refund (the amount, and "Received" when it came), Printed,
  Space.
* **A return** (`/{id}`): the name with the import's name and the space
  under it; a "Refund received" or "Not printed yet" pill. The label
  exactly as it prints, Print (htmx; "Print again?" within ten minutes of
  a print that came out, "Send it again?" while it hasn't; a printer or
  print computer that is off says so on the button and the label stays on
  the return) and Change position. The refund (`#refund`): the amount (or
  "Not filled in") and "Mark refund as received", or "Refund received on
  <day>." with Undo (`POST /{id}/refund-received`, `received=1|0`). The
  details (`#details`): the note and the refund amount, Save changes.
* **Position the label** (`/{id}/label`): the fixed 4 × 6 frame over the
  page picture (`max_px` 1600), everything outside it darkened; drag,
  wheel, pinch, arrow keys and + / − move and zoom the page; Rotate,
  Actual size and the page picker follow `Crop::rotated_clockwise` and
  `Crop::actual_size`; Fit snaps to the label found on the page
  (`pages[].suggested`, else asked once of
  `/admin/returns/labels/{id}/pages/{i}/fit`, the suggestion endpoint's
  frame as `{x, y, width, height, rotation}`), and to `Crop::fit` of the
  page when that fails; the print size turns orange below 90 % (PDF) or
  above 100 % (pictures). The frame is posted as `page_index`, `x`, `y`,
  `width`, `height`, `rotation` in this contract's crop space and checked
  by `set_crop`. The switch "Remember this position for labels like this
  one" ("Replace the saved position for labels like this one" when the
  layout has one) follows Saved positions above; there is no switch for a
  picture.
* **Saved positions** (`/positions`): every saved position (name, page
  size, print size, uses) with Delete
  (`POST /templates/{id}/delete`).

## As built

Readings of this contract the code follows, where the text above leaves
room:

* **Migration 4005** (`4005_returns_print_and_refund.sql`) drops the
  case's owner, shop, order number, tracking number, carrier, status,
  request, drop-off and refund-due days, refunded amount, dispute and
  cancel columns; renames `refunded_on` to `refund_received_on` and keeps
  it only for cases that were `refunded` in full (a partly refunded or
  cancelled case waits again); drops `labels.fields` and adds
  `labels.framed_at`; drops `templates.shop_id`; drops `returns.shops`,
  `returns.timeline` and `returns.reminders_sent`; and deletes the
  `returns.reminders` job rows and the four `returns.*` reminder
  notifications. Its temporary `returns_4005_backfill` policies are dropped
  in the same transaction. Forward-only.
* **Spaces you are not in.** Importing into a space you are not a member
  of is 403 "you are not a member of this space" (the kernel's access
  check), not 404. Unknown case, label or template ids are 404.
* **Template versions** go up when a matching import or label uses the
  template (`use_count`, `last_used_at`).
* **Clock.** `prints.created_at` and `labels.framed_at` come from the app
  clock, so the 10-minute window follows the server's clock (and
  `FakeClock` in tests).
* **Label preview.** Storing a missing render bumps the label's version.
  The print path renders a missing render but does not store it.
* **Failed submissions** mark the print `failed` and never trigger the
  "print again?" question; the same `Idempotency-Key` may retry and
  resubmit, answered with `replayed: true`.
* **Cases without a label** exist only from before labels were required
  (`POST /cases` is gone); they offer `edit` only, and print answers 409
  `returns.no_label`.
* **The console's note** turns the browser's CR LF line breaks into LF
  before saving.
* **Fixtures** live in `modules/returns/tests/api/common.rs` (one test
  binary, one template database), not in testkit, so testkit does not
  depend on modules.

## Done when (returns builder)

* Migrations pass the catalog test; `.sqlx` regenerated; `scripts/ci.sh`
  passes (fmt, clippy `-D warnings`, `cargo sqlx prepare --check`, every
  test).
* Migration 4005 checked on a seeded 4004 database (`scripts/dev-seed.sh`
  at the commit before it, then `scripts/dev-db.sh migrate`) and from
  empty: the four tables left, their grants and FORCE row-level security,
  no `%backfill%` policy, no `returns.reminders` job and no `returns.*`
  reminder notification; only a fully refunded case keeps its day.
* HTTP tests with `FakeRenderer` for every endpoint, including: import a
  PDF and an image (crop suggested, the name chain, warnings), the same
  file twice (`already_imported`), a saved position on the next import
  (the two position flags), replacing positions by layout (a picture
  replaces nothing), crop validation errors, page and label previews (PNG
  sizes), print (202) also after the refund came, replay with the same
  key, reprint within 10 minutes (409 with type `/problems/recently-printed`)
  and with `confirm`, a moved frame printing without the question, two
  concurrent prints, print without `printing.print` (403), the job-update
  subscription setting `printed_at` once; the PATCH rules (note, amount,
  clear, the refund mark set, kept and undone, a PATCH that changes
  nothing); the list filters and paging; the summary per currency
  (received, deleted and deleted spaces left out); the removed routes.
* **The print path is exact**: `printing::raster::image_to_bitmap(label.png())
  .as_bytes() == label.packed()`, and the ZPL of a queued job is
  `zpl::graphic_label` of those bits.
* Render errors map as in render.md (`FakeRenderer::failing`).
