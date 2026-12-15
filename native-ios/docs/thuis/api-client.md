# The API client

Owner: core. Everyone uses it; nobody but core changes how it is made.

## Where things are

| What | Where |
|---|---|
| The server's document | `thuis openapi` (the backend binary prints it; OpenAPI 3.1 from utoipa) |
| The app's document, checked in | `native-ios/openapi/thuis.json` |
| What it was made from | `native-ios/openapi/thuis.source` (the raw document's SHA-256, the binary's build time, the backend commit, "+ uncommitted" when its checkout had changes) |
| How the app's document is made from the server's | `native-ios/scripts/openapi/prepare.mjs` (Node, runs on Linux) |
| Generator configuration | `native-ios/openapi/openapi-generator-config.yaml` (`types` + `client`, `public`, `idiomatic` naming) |
| The pinned generator | `native-ios/scripts/openapi/Package.swift` (swift-openapi-generator 1.14.4, a tool package the app never links) |
| The generated Swift, checked in | `Packages/InventoryKit/Sources/ThuisAPI/Generated/*.swift` (target `ThuisAPI`) |
| Runtime packages | swift-openapi-runtime 1.13.4, swift-openapi-urlsession 1.4.0, swift-http-types 1.8.0, all `exact:` in `Package.swift` |

Ahead-of-time generation, not the build plugin: the generated types are readable on Linux (where
the builders work), the app project needs no plugin trust flags, and a server change shows up as a
reviewable diff of `thuis.json` and the Swift.

## Regenerating

```sh
# from the worktree root; reads a thuis binary, never runs the server
native-ios/scripts/openapi/generate.sh --thuis ~/thuis-dev/src/backend/target/debug/thuis   # the shared dev server's build (dev-loop.md)
native-ios/scripts/openapi/generate.sh --thuis /home/walid/inventory-app/backend/target/debug/thuis  # the main checkout's, read-only, when it exists
# or from a saved document
native-ios/scripts/openapi/generate.sh --spec /path/to/openapi.json
# only the Swift again, from the checked-in thuis.json
native-ios/scripts/openapi/generate.sh
# is thuis.json current for this document?
node native-ios/scripts/openapi/prepare.mjs /path/to/openapi.json --check
```

`generate.sh` runs `prepare.mjs` here, writes `thuis.source`, then runs the generator on the Mac
through `mac.sh shell`, and copies the nine generated files back. Commit `thuis.json`,
`thuis.source` and `Generated/` together, then run `mac.sh test` and `mac.sh build`. Only core
regenerates; an area that needs a newer server document asks core. The generated code is never
edited by hand; a conflict in it is resolved by regenerating.

**When.** The backend is still being finished while the app is built, so core regenerates (and
runs `node scripts/openapi/reasons.mjs --check`) before **each** merge and before the archive of
build 19, from a binary built from the main branch's latest commit (the shared dev server's
build, dev-loop.md, never a build inside the main checkout). A newer document that only adds
operations or optional fields is safe for the areas; a removed or renamed one is announced to the
areas before the merge.

`prepare.mjs` changes the server's document in exactly these ways (each is in its header):

1. Drops every operation the server marks with `x-thuis-audience` (browser, agent, console,
   probe: the sign-in and invite pages, the print agent's and `thuis-backup`'s routes, the
   console's own tools, the health probes; backend request 4, done), plus any id in its
   `DROPPED` list (empty today). The app opens `/auth/login` and `/invite/{code}` by URL.
2. Drops component schemas nothing kept refers to.
3. Adds a schema the server refers to without publishing it, from its `MISSING_SCHEMAS` list; it
   warns while it does so and notes when the server publishes it. Empty today: the server
   publishes `ReturnsCaseFilter` and `ReturnsCaseSort` (backend request 2, done).
4. Rewrites a nullable reference (`"x": {"oneOf": [{"$ref"}, {"type": "null"}]}`, required) as a
   plain optional reference. Generator 1.14 skips the `null` branch and with it the whole
   property (`ReturnsCase.shop`, `InventoryContainerDetail.qr` would vanish). Optional decodes
   `null` and a missing key alike. In a request body nil is left out, which the server reads as
   "not given": to **clear** a field, use the body's `clear: [...]` list, never a nil.

`thuis.source` names the backend commit: the last commit that touched `backend/` for a binary
built in a git checkout, or the `COMMIT` file above an exported copy's `backend/` (the shared dev
server's, dev-loop.md), marked "(exported)".

Result today: 146 operations, 189 schemas, from the shared dev server's binary built at
2026-12-15 05:30 from backend `173828c` (`thuis.source`). It has `Me.account_url` (Account's
Passkeys row, sign-in.md) and `space_id` on `returns_summary_get` (returns.md, "One summary for
one space").

## Making requests

Get the `Client` from the composition root. Every request goes through two middlewares
(`ThuisClientFactory`): `ThuisHeadersMiddleware` (`Accept-Language: nl|en`, `User-Agent:
Thuis-iOS/<version>`) and `BearerAuthMiddleware` (`Authorization: Bearer <token>`; a 401 is
reported to the session once and never retried). Dates are RFC 3339 with or without fractions
(`ThuisDateTranscoder`).

Operation names are the server's operation ids in lower camel case, prefixed with the module:
`inventory_item_update` -> `client.inventoryItemUpdate(path:headers:body:)`, `returns_case_print`
-> `client.returnsCasePrint(...)`, `me_get` -> `client.meGet()`. Schemas are module-prefixed too
(`Components.Schemas.InventoryItemDetail`, `Components.Schemas.ReturnsCase`).

Each output is an enum of the documented statuses plus `.undocumented(statusCode:_:)`. Handle
the success case, turn every documented problem case into `ThuisProblem(problem)`, and treat
`.undocumented` as `ThuisProblem(status:code: .unknown)`. Core provides one helper per shape so
areas do not repeat the switch (`try output.value(or:)`, core.md "Helpers"); until it lands,
switch by hand.

### Versions: ETag and If-Match

Every row has `version` (from 1). Responses that return a row carry `ETag: "<version>"`
(`output.ok.headers.eTag`). Every PATCH, DELETE, move and restore **requires** `If-Match:
"<version>"` of the row the person edited: `RowVersion(row.version).ifMatch`. Outcomes:

| Status | Meaning | What the app does |
|---|---|---|
| 428 `precondition_required` | `If-Match` missing | a bug: never ship it |
| 412 `precondition_failed` | someone else changed it since | refetch the row, show "This changed on another device. Here is the latest." with the new values, let the person redo the change; never resend blindly |
| 404 `not_found` | gone, or no access | remove it from the cache, go back, say it was removed |

Exceptions without `If-Match`: photo content and thumbnail PUT (content-addressed, idempotent),
QR create, delete and bind, returns' receipt PUT and DELETE. `If-None-Match` is used only for
`GET .../content` of files (the ETag is the SHA-256): send it when the bytes are cached.

### Edits: send only what changed

Every PATCH form compares its fields with the row it was opened on, field by field
(`FieldChange(original:edited:)`): an unchanged field is **left out** of the body, a changed one
is sent, an emptied one goes into the body's `clear` list (an empty text field counts as
emptied). Sending an unchanged value is not harmless: returns' `drop_off_by` sent unchanged pins
the deadline (`drop_off_by_set`) so it stops following the shop's days, and any field sent
unchanged overwrites what someone else changed meanwhile under the same version. Each area tests
its forms for this (an untouched form sends `{}`).

Date-only fields the person did not pick are left out too, so the server uses its own "today"
(Europe/Brussels) rather than the phone's: a drop-off, refund or dispute day defaults to today in
the form, and is sent only when the person changed it.

### File uploads

Raw uploads (labels, receipts, item photos, recognition) send the real `Content-Type` and, where
the operation takes one, `X-File-Name: FileNameHeader.value(for: name)`: percent-encoded UTF-8,
the server refuses anything else (422 `returns.file_name_invalid`). HEIC is converted before
upload where the server does not accept it (labels and receipts: JPEG; recognition: WebP or
JPEG, inventory.md). Receipts are uploaded fresh for each use (returns.md, "Receipts").

### Idempotency-Key

`returns_case_print` and `printing_jobs_create` take `Idempotency-Key`. One `IdempotencyKey.make()`
per tap; reuse it only to retry that same tap after a transport failure; a confirmed reprint
("Print again?") is a new tap with a new key. `Idempotent-Replayed: true` on the response means
the server answered from the first attempt. A 503 `returns.print_in_progress` means the same key
is still being recorded: retry the same key after a second. The inventory import is idempotent
by row ids and needs no key. Item and photo creates take one once the backend has request 3
(README); inventory's drafts send their own key then (cache-and-sync.md).

### Paging

Two shapes, never mixed:

- **Lists** (`returns_case_list`, `events_notifications_list`, `platform_files_list`, ...): pass
  the previous page's `next_after` as `after`, unchanged, with the same filters and sort; `null`
  means the last page. A 422 with reason `<module>.list_restart` means start again from the first
  page. In an order that is not by id (`returns_case_list` with `sort=due`) a row that changed
  between pages can come again on a later page: keep the newest copy by `id` (higher `version`,
  else the later page).
- **Inventory sync**: cursor plus `page`, see cache-and-sync.md.

### Problems

Every refusal is `application/problem+json`: `{type, title, status, detail, code, reason, params}`.
`ThuisProblem(problem, retryAfter:)` keeps what the app needs. Text comes from `ProblemTexts`
(README "Strings"): the reason's text when an area claims it; for a reason no area knows, the
server's English `detail` in English and the code's text in Dutch; with no reason, the code's
text. `title` is never shown. Kernel refusals (401, 403, 404, 412, 428) and many module 409s have
no reason.

| Code | App behaviour |
|---|---|
| `unauthenticated` (401) | session ended (sign-in.md); the screen shows nothing, the shell shows sign-in |
| `forbidden` (403) | "You can't do this here." and refresh `/me` (a role may have changed); screens hide what `/me` says the person may not do, so this is rare |
| `not_found` (404) | "This was removed." and leave the screen; remove it from the cache |
| `conflict` (409) without a reason | "This can't be done right now." The area words the ones it can foresee per operation instead (inventory.md, "Refusals") |
| `precondition_failed` (412) | see "Versions" above |
| `too_many_requests` (429) | wait `Retry-After` before the person may try again; say "Too many tries. Try again in a minute." |
| `unavailable` (503) | "Thuis is not reachable right now." keep the cached view; a 503 from a busy database (no reason) may be retried once after a second |
| `payload_too_large` (413), `unsupported_media_type` (415) | the area's file texts (label editor, photos) |
| `invalid` (422) | the reason's text, next to the field named in `params.field` when there is one |
| `internal` (500), unknown | "Something went wrong. Try again." |

Transport errors (`URLError`) are not problems: offline is shown as offline (cache-and-sync.md).
