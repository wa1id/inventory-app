# Area: returns

Return cases: what was sent back, by when it must be dropped off, what refund is due and when,
and printing the return label. Server contract: `backend/docs/contracts/returns.md`; intended
behaviour and English wording: the admin console's returns pages
(`backend/modules/returns/src/console/{list,case,editor,shops,strings}.rs`). Merges last.

## Owns

- `Sources/FeatureReturns/`, `Tests/FeatureReturnsTests/`
- `App/Screens/Returns/` (new), `AppTests/Returns/`, `UITests/Returns/`
- `scripts/strings/native/returns.ts` and the `returns` block of `locales/nl.ts`

## Public types (FeatureReturns)

| Type | What |
|---|---|
| `ReturnsReasons` (skeleton) | the reasons returns gives texts for |
| `ReturnsCacheSchema` | `returns_cases`, `returns_summary`, `returns_lists` (JSON as received, for instant and offline read-only display) |
| `ReturnsStore` (`@MainActor @Observable`) | lists (`returns_case_list`, `sort=due`, paging with `after`, `list_restart`), summary, case detail with timeline, refresh on events |
| `ReturnsActions` | drop off, refund (full and partial), dispute, cancel, reopen, edit, receipt, delete/restore, all with `If-Match` |
| `ReturnsPrinter` | print with `Idempotency-Key`, the "recently printed" confirm, printer status |
| `ReturnsFeature` | `ThuisFeature` for key `returns`; `receive` refreshes on `returns.*` and `printing.job_updated` |
| `ReturnsProblemTextProvider` | `ProblemTextProvider` for `ReturnsReasons.all` |
| `ReturnsTabRoot`, `ReturnsHomeCard` (app target) | the tab's root and the Home card |

## Screens

- **Returns tab**: the money summary on top ("€84.50 waiting in 3 returns", overdue first, next
  drop-off date; from `returns_summary_get`, per currency), then the case list in the server's
  `due` order with the console's filters (Open, Late, Done, All). Each row: title, shop, status
  in words, the next date ("Drop off by Fri 12 Dec", "Refund due Mon 5 Jan", "12 days late"),
  amount. Pull to refresh. Empty: "No returns yet. Share a return label to Thuis or tap +."
- **Add**: "+" offers "Import a label" (label editor's `LabelImportFlow`: Files, Photos, camera)
  and "Without a label" (`returns_case_create`).
- **Case**: status, dates, amounts, shop, order number, tracking, notes, receipt, the label's
  preview (`returns_label_preview`, 1-bit 812x1218), the timeline (`returns_case_timeline`), and
  the action buttons exactly as `ReturnsCase.actions` lists them (`print`, `drop_off`, `refund`,
  `dispute`, `cancel`, `reopen`); the app never decides which actions apply.
  "Edit label" opens `LabelCropEditor(labelID:)`; "Add a new label" opens `LabelImportFlow` for
  this case.
- **Drop-off**: date (default today, never in the future), confirm. **Refund**: amount (full by
  default), date; partial leaves it open. **Dispute**, **Cancel** (reason), **Reopen**.
- **Shops** (from Account or the case): `returns_shop_*`, default refund days and drop-off days.

## Print

`returns_case_print` with `{copies, confirm: false}` and a fresh `Idempotency-Key` per tap
(api-client.md). 202: `{print, printer: PrinterStatus, replayed}`: "Sent to the printer." and, when
`printer.state` is not `ready`, say why (`computer_off`: "The printer's computer is off. It will
print when it's back.", `printer_off`, `not_set_up`). A 409 of type `/problems/recently-printed`
(reason `returns.recently_printed`, params `minutes`, `status`): ask "Print again?" when the last
print's status is `printed`, "Send it again?" otherwise, with the console's sentence; on yes,
send `confirm: true` with a **new** key. Printing outcomes arrive as `printing.job_updated` events
and as in-app notifications (`printing.job_printed`, `_expired`, `_failed`); a notification's
`job_id` finds the case through `returns_print_find`.

## Reminders

The server sends reminders as notifications (`returns.drop_off_due`, `returns.refund_due`,
`returns.refund_due_yesterday`, `returns.refund_overdue`, data `{case_id, space_id}`). Build 19
shows them in core's notifications list on Home, opening `thuis://returns/case/<id>`; the texts are
core's (README "Strings"). Returns also marks late cases in its own list. No local notifications
and no push in build 19.

## Strings

`native/returns.ts`, group `returns`: every screen, the summary sentences (plural-aware), status
words, action buttons and confirmations, print messages, and `returns.problems.<reason>` for
`ReturnsReasons.all` with their params. The console's English is the reference (README
"Strings" for the wording rules); Dutch is written for each. Money: `Decimal` cents with the
case's currency and `FormatStyle.Currency` in the person's locale; never `Double`.

## Tests

Unit (recorded fixtures): list paging and `list_restart`, summary decoding, actions send
`If-Match` and map 412, print key per tap and the confirm flow with a new key, `actions` drive
the buttons, event refresh, every reason has a text (the reasons list from
`backend/modules/returns/src/errors.rs` in `Fixtures/reasons.txt`). App-hosted: the store against
a replaying transport. UI: import a label (with label editor merged), print, mark dropped off.
Screenshots: list, case, summary, print confirm; light, dark, Dutch.
