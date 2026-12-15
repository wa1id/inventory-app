# Area: returns

Return cases: what was sent back, by when it must be dropped off, what refund is due and when,
and printing the return label. Server contract: `backend/docs/contracts/returns.md`; intended
behaviour and English wording: the admin console's returns pages
(`backend/modules/returns/src/console/{list,case,editor,shops,strings}.rs`). Merges last.

## Owns

- `Sources/FeatureReturns/`, `Tests/FeatureReturnsTests/`
- `App/Screens/Returns/` (new, with `Demo/`), `AppTests/Returns/`, `UITests/Returns/`
- `scripts/strings/native/returns.ts` and the `returns` block of `locales/nl.ts`

## Public types (FeatureReturns)

| Type | What |
|---|---|
| `ReturnsReasons` (skeleton) | the reasons returns gives texts for (= `Fixtures/reasons.txt`; `printing.*` included) |
| `ReturnsCacheSchema` | `returns_cases`, `returns_summary`, `returns_lists` (JSON as received, for instant and offline read-only display) |
| `ReturnsStore` (`@MainActor @Observable`) | lists (`returns_case_list`, `sort=due`, paging with `after`, `list_restart`, newest copy by id), summary, case detail with timeline, refresh on events |
| `ReturnsActions` | drop off, refund (full and partial), dispute, cancel, reopen, edit, receipt, delete/restore, all with `If-Match` where the contract asks it, PATCH with changed fields only |
| `ReturnsPrinter` | implements LabelEditor's `LabelPrinting`: print with one `Idempotency-Key` per tap, the "recently printed" question with a new key, the printer's state (`printing_status_get`), all words |
| `ReturnsFeature` | `ThuisFeature` for key `returns`; `receive` refreshes on `returns.*` and `printing.job_updated`; `open(_:)` for `thuis://returns/case/<id>`; `open(notification:)` for `returns.*` and `printing.*` |
| `ReturnsProblemTextProvider` | `ProblemTextProvider` for `ReturnsReasons.all` |
| `ReturnsTabRoot`, `ReturnsHomeCard`, `ReturnsFeatureViews` (app target) | the tab's root, the Home card, `ThuisFeatureViews` (Account rows: "Shops") |

FeatureReturns is linked by the share extension (for `ReturnsPrinter`): keep it extension-safe
(no `UIApplication.shared`; README, "Shared files").

## Screens

- **Returns tab**: the money summary on top ("€84.50 waiting in 3 returns", overdue first, next
  drop-off date; from `returns_summary_get`, per currency, for the switcher's choice: with one
  space chosen, that space's own, below), then the case list in the server's
  `due` order with the console's filters (Open, Late, Done, All). Each row: title, shop, status
  in words, the next date ("Drop off by Fri 12 Dec", "Refund due Mon 5 Jan", "12 days late"),
  amount. Pull to refresh. Empty: "No returns yet. Share a return label to Thuis or tap +."
  The list is a drop target for a PDF or image file (iPad drag and drop, and dragging from Files
  in split view): it starts label editor's `LabelImportFlow` with that file.
- **Add**: "+" offers "Import a label" (label editor's `LabelImportFlow`: Files, Photos, camera,
  Paste) and "Without a label" (`returns_case_create`, space by `NewThingSpace.resolve(permission:
  "returns.write", ...)`). Both shown only when the person may write returns somewhere.
- **Case**: status, dates, amounts, shop, order number, tracking, notes, receipt, the label's
  preview (`returns_label_preview`, 1-bit 812x1218), the timeline (`returns_case_timeline`), and
  the action buttons exactly as `ReturnsCase.actions` lists them (`print`, `drop_off`, `refund`,
  `dispute`, `cancel`, `reopen`); the app never decides which actions apply ([] for a viewer).
  "Edit label" opens `LabelCropEditor(labelID:)`; "Add a new label" opens `LabelImportFlow` for
  this case. Both only when `actions` is not empty (the person may write).
- **Drop-off**: date (shown as today, never in the future; sent only when changed, so the
  server's Brussels today applies), optional receipt (below), confirm. **Refund**: amount (full
  by default), date (as drop-off); a partial refund leaves it open. **Dispute**, **Cancel**
  (note), **Reopen**.
- **Edit**: the case's fields; the body holds only the fields the person changed
  (`FieldChange`), emptied ones in `clear`. Above all `drop_off_by`: sent only when the person
  changed it, because a sent value pins the deadline (`drop_off_by_set`) and it stops following
  the shop's drop-off days. Test: opening Edit and saving without a change sends `{}`.
- **Shops** (Account row, and from the case's shop): `returns_shop_*`, default refund days and
  drop-off days; per shop its **remembered label positions** (`returns_template_list` filtered
  to the shop: page size, last used, uses), each deletable (`returns_template_delete` with
  `If-Match`), as the console's Shops page.

## Receipts

A receipt is made for its return (backend returns.md, "Drop-off and receipt"): each receipt is a
**new upload of the person's own**, right before it is used: `POST /api/v1/files?space_id=<the
case's space>` with the photo or PDF (camera photos converted from HEIC to JPEG first,
`X-File-Name` percent-encoded), then `receipt_file_id` in the drop-off, or `PUT /receipt`. Never
offer to pick an existing file and never reuse an upload for a second case: that is 422
`returns.receipt_in_use`. Removing a receipt is `DELETE /receipt` (the file stays the server's).

## Print

`ReturnsPrinter` (FeatureReturns), used by the case screen and, through `LabelPrinting`, by the
import flow in the app and the share extension:

- Before Print: `statusLine()` reads `printing_status_get` and words a printer that is not ready
  (`computer_off`: "The printer's computer is off. It will print when it's back.",
  `printer_off`, `not_set_up`); shown under the button. Print stays enabled (the job waits two
  minutes for the printer).
- `print(caseID:)`: `returns_case_print` with `{copies: 1, confirm: false}` and a fresh
  `Idempotency-Key`, the same key for a retry of a transport failure of the same tap, and for a
  503 `returns.print_in_progress`. 202: `{print, printer, replayed}`: "Sent to the printer." and,
  when `printer.state` is not `ready`, why.
- A 409 of type `/problems/recently-printed` (reason `returns.recently_printed`, params `minutes`,
  `status`): `.askAgain`, "Print again?" when the last print's status is `printed`, "Send it
  again?" otherwise, with the console's sentence; on yes, `printAgain(caseID:)` sends
  `confirm: true` with a **new** key.
- 409 `printing.no_printer`: "No label printer is set up yet." Other refusals: their texts.
- Printing outcomes arrive as `printing.job_updated` events (refresh the case) and as in-app
  notifications (`printing.job_printed`, `_expired`, `_failed`); `open(notification:)` finds the
  case of a notification's `job_id` through `returns_print_find` and opens it.

## Reminders

The server sends reminders as notifications (`returns.drop_off_due`, `returns.refund_due`,
`returns.refund_due_yesterday`, `returns.refund_overdue`, data `{case_id, space_id}`). Build 19
shows them in core's notifications list on Home; tapping one calls `open(notification:)`, which
opens the case; the texts are core's (README "Strings"). Returns also marks late cases in its own
list. No local notifications and no push in build 19.

## Strings

`native/returns.ts`, group `returns`: every screen, the summary sentences (plural-aware), status
words, action buttons and confirmations, print and printer-state messages, shops and their
positions, and `returns.problems.<reason>` for `ReturnsReasons.all` with their params. The
console's English is the reference (README "Strings" for the wording rules); Dutch is written for
each. Money: `Decimal` cents with the case's currency and `FormatStyle.Currency` in the person's
locale; never `Double`. Returns also reviews core's Privacy paragraph about return labels (names
and addresses, amounts).

## Tests

Unit (recorded fixtures): list paging, `list_restart` and newest-copy-by-id, summary decoding,
one space's summary (`space_id` sent, its own figures and drop-off line, zeros outside the
scope, switching never shows another choice's figures, old one-space copies dropped),
actions send `If-Match` and map 412, edit sends only changed fields (`drop_off_by` untouched is
not sent), date defaults not sent, a receipt is uploaded fresh per use, print key per tap, the
confirm flow with a new key, `print_in_progress` retries the same key, `actions` drive the
buttons, event refresh, `open(notification:)` for a printing kind through `returns_print_find`,
every reason has a text (`reasons.txt` equality, in the skeleton). App-hosted: the store against a
replaying transport. UI: print, mark dropped off (with label editor merged: import a label).
Screenshots: list, case, summary, print confirm, shops; light, dark, Dutch.

## Decisions (where the contract was silent)

Taken while building build 19; each in the spirit of the sections above.

- **Days are the household's.** Every `format: date` day is a Europe/Brussels calendar day
  (`ReturnsDay`): "today", "tomorrow", "3 days late" and the date pickers count Brussels days on
  any phone, as the server and the console do. A day the person leaves untouched (drop-off,
  money received) is not sent, so the server's today applies.
- **Words.** Days are written in the copy's language (`returns.dateLocale`: en_GB, nl_BE: "Fri
  18 Dec", another year adds " 2027"); money in the phone's region with the case's currency.
  Totals in several currencies are joined with " + ". The due words are the console's
  `due_words`; a drop-off within two days is the warning tone.
- **One summary for one space.** With one space chosen in the switcher, the money card (the
  tab's and Home's) asks `returns_summary_get` with `space_id` (and no `scope`, as the list
  does) and shows that answer's top-level figures, the drop-off line included: the server counts
  them for that space alone (backend returns.md, "Money waiting"; backend request 7). My spaces
  and All ask without `space_id`. The app never works figures out from `spaces[]`. A space the
  person cannot see answers zeros, "Nothing is waiting." The store keeps each summary with the
  selection it was asked for and shows it only under that selection, so switching never shows
  another choice's figures (the phone's copy for the new choice comes at once, then the
  server's); an answer for a choice the switcher has left only goes to the cache.
- **Reprint.** The app never decides that a label was printed recently: the server's 409
  `returns.recently_printed` is the question. Its sentence comes from `params.minutes` and
  `params.status`; without them, the plain "This label was printed a moment ago" text.
- **Cache.** `returns_cases` keeps each case's JSON, its label and its timeline
  (`timeline_json`); a copy is replaced only by a newer or equal `version`. `returns_lists`
  keeps every page shown, so offline shows what was seen, with "Last updated …".
  `returns_summary` keeps one summary per choice (`mine`, `all`, `space:<id>`); migration
  `returns.2-summary-of-one-space` drops the one-space copies an earlier build kept, which held
  every space's figures.
- **Events.** A `returns.*` or `printing.job_updated` event refreshes, once per burst (500 ms),
  what has been read: the list when the tab was opened, otherwise Home's summary when only the
  card was read, and the cases on screen or opened. Nothing is fetched that nobody showed.
- **A refresh keeps the pages shown.** An event, an action or pull to refresh loads the first
  page and follows `next_after` for as many pages as were shown (at most 10), so the rows
  further down and the place in the list stay, and `returns_lists` keeps every page. A later
  page that fails leaves the fresh pages before it and the "load more" retry. A filter or space
  change starts at one page again.
- **Delete with Undo.** Delete asks first, closes the case and offers Undo on the list (pinned
  above it) until dismissed or the space changes. Undo is `returns_case_restore` with `If-Match`
  of the deleted row's version, which is the version the delete answered plus one.
- **Rights.** A 403 refreshes `/me` (the person's spaces or role changed) and shows the
  server's words. Viewers see no "+", no Edit or Delete, no receipt or label buttons: the same
  rule as the actions, `actions` empty.
- **Where a typed-in return goes.** `NewThingSpace.resolve`; when the switcher names no single
  space and several are writable, the form shows them (personal first) starting at the
  remembered one, and remembers the choice under label editor's `LabelSpaceMemory` key, so
  "Import a label" and "Without a label" share it.
- **Notices.** The answer to an action (and the list's Undo) is pinned above the list, never a
  row: a row scrolled away is neither seen nor read by VoiceOver. A refusal keeps the sheet open
  with what was typed; a 412 or 404 closes it and the case shows the latest.
- **A sheet keeps the case it opened on.** Edit, Dropped off, Money received, Dispute and
  Cancel hold the copy of the case the person opened them on (`ReturnsOpenSheet`; the Edit form
  also in `ReturnsCaseForm.opened`): their form, the prefilled amount and `If-Match` come from
  it, never from a newer copy an event brings while the sheet is open. A change made meanwhile
  on another phone is then the 412 above, not overwritten by the sheet's older values (a
  tracking number cleared, a drop-off day pinned, a refund counted twice).
- **Field refusals.** Edit and "Without a label" show each field under its own label (the UI
  kit's labelled field). A 422 that names one of their fields in `params.field`
  (`ReturnsFormField`: `shop_name` and `shop` are the shop) shows its words under that field;
  other refusals stay one line at the bottom. The text fields take at most the console's
  characters: name 120, shop 80, order number 80, tracking number 60, notes 2000.
- **Shops** are an Account row ("Shops") and a link from a case's shop. Days are typed per shop
  and saved with Save (sent fields only, emptied ones in `clear`); a saved position is deleted
  from a swipe, the context menu or VoiceOver's actions, after a question.
- **Drop target.** A PDF or picture dropped on the list is copied out of the drag's temporary
  file and opened in label editor's import, as "Import a label" with that file.
- **Demo mode** answers the list, summary, the six seeded returns with their timelines, shops and
  positions from recorded answers mapped to the demo person's spaces, and changes cases in
  memory for the actions. The summary with `space_id` is the recording for Home (where every
  recorded open return is) and zeros for any other space. Debug launch arguments for
  screenshots and UI tests: `-returnsCase <id>`,
  `-returnsShow shops|ask-again|drop-off|refund|edit|new|import`.
- **Print again in the import flow.** Label editor's preview step answered "no" when its alert
  closed, before the "Print" button's task ran, so "Print again?" never printed; the alert's
  binding no longer answers (its buttons do).
