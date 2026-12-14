# The API client

Owner: core. Everyone uses it; nobody but core changes how it is made.

## Where things are

| What | Where |
|---|---|
| The server's document | `thuis openapi` (the backend binary prints it; OpenAPI 3.1 from utoipa) |
| The app's document, checked in | `native-ios/openapi/thuis.json` |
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
# from the worktree root; reads the main checkout's binary, never runs the server
native-ios/scripts/openapi/generate.sh --thuis /home/walid/inventory-app/backend/target/debug/thuis
# or from a saved document
native-ios/scripts/openapi/generate.sh --spec /path/to/openapi.json
# only the Swift again, from the checked-in thuis.json
native-ios/scripts/openapi/generate.sh
# is thuis.json current for this document?
node native-ios/scripts/openapi/prepare.mjs /path/to/openapi.json --check
```

`generate.sh` runs `prepare.mjs` here, then the generator on the Mac through `mac.sh shell`, and
copies the nine generated files back. Commit `thuis.json` and `Generated/` together, then run
`mac.sh test` and `mac.sh build`. Only core regenerates; an area that needs a newer server
document asks core. The generated code is never edited by hand; a conflict in it is resolved by
regenerating.

`prepare.mjs` changes the server's document in exactly these ways (each is in its header):

1. Drops operations the app never calls: the browser pages (`identity_auth_login`,
   `identity_auth_callback`, `identity_invite_open`, `identity_invite_confirm`,
   `identity_login_link_*`, `identity_auth_logout_form`, `identity_auth_csrf`), the print agent's
   and `thuis-backup`'s routes (`printing_agent_*`, `platform_system_backup_report`), and the
   console's own tools (`events_jobs_*`, `platform_audit_list`, `system_health_get`,
   `system_readiness_get`). The app opens `/auth/login` and `/invite/{code}` by URL.
2. Drops component schemas nothing kept refers to.
3. Adds `ReturnsCaseFilter` and `ReturnsCaseSort`, which the server refers to without publishing
   (backend request 2); it warns while it does so and notes when the server publishes them.
4. Rewrites a nullable reference (`"x": {"oneOf": [{"$ref"}, {"type": "null"}]}`, required) as a
   plain optional reference. Generator 1.14 skips the `null` branch and with it the whole
   property (`ReturnsCase.shop`, `InventoryContainerDetail.qr` would vanish). Optional decodes
   `null` and a missing key alike. In a request body nil is left out, which the server reads as
   "not given": to **clear** a field, use the body's `clear: [...]` list, never a nil.

Result today: 145 operations, 189 schemas.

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
QR create, delete and bind. `If-None-Match` is used only for `GET .../content` of files (the
ETag is the SHA-256): send it when the bytes are cached.

### Idempotency-Key

`returns_case_print` and `printing_jobs_create` take `Idempotency-Key`. One `IdempotencyKey.make()`
per tap; reuse it only to retry that same tap after a transport failure; a confirmed reprint
("Print again?") is a new tap with a new key. `Idempotent-Replayed: true` on the response means
the server answered from the first attempt. The inventory import is idempotent by content and
needs no key.

### Paging

Two shapes, never mixed:

- **Lists** (`returns_case_list`, `events_notifications_list`, `platform_files_list`, ...): pass
  the previous page's `next_after` as `after`, unchanged, with the same filters and sort; `null`
  means the last page. A 422 with reason `<module>.list_restart` means start again from the first
  page.
- **Inventory sync**: cursor plus `page`, see cache-and-sync.md.

### Problems

Every refusal is `application/problem+json`: `{type, title, status, detail, code, reason, params}`.
`ThuisProblem(problem, retryAfter:)` keeps what the app needs. Text comes from `ProblemTexts`
(README "Strings"): the reason's text when an area claims it, else the code's. `title` and
`detail` are English for logs only. Kernel refusals (401, 403, 404, 412, 428) have no reason.

| Code | App behaviour |
|---|---|
| `unauthenticated` (401) | session ended (sign-in.md); the screen shows nothing, the shell shows sign-in |
| `forbidden` (403) | "You can't do this here." and refresh `/me` (a role may have changed) |
| `too_many_requests` (429) | wait `Retry-After` before the person may try again; say "Too many tries. Try again in a minute." |
| `unavailable` (503) | "Thuis is not reachable right now." keep the cached view |
| `payload_too_large` (413), `unsupported_media_type` (415) | the area's file texts (label editor, photos) |
| `invalid` (422) | the reason's text, next to the field named in `params.field` when there is one |
| `internal` (500), unknown | "Something went wrong. Try again." |

Transport errors (`URLError`) are not problems: offline is shown as offline (cache-and-sync.md).
