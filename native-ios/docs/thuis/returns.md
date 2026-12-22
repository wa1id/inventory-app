# Area: returns

A return is a label to print, an optional note, an optional refund amount, and a "refund
received" mark the person sets and can undo. Printing the label means the parcel is on its way;
there are no statuses, deadlines, reminders, receipts, shops or history. Server contract:
`backend/docs/contracts/returns.md`; intended behaviour and English wording: the admin console's
returns pages (`backend/modules/returns/src/console/{list,case,editor,positions,strings}.rs`).

## Owns

- `Sources/FeatureReturns/`, `Tests/FeatureReturnsTests/`
- `App/Screens/Returns/` (with `Demo/`), `AppTests/Returns/`, `UITests/Returns/`
- `scripts/strings/native/returns.ts` and the `returns` block of `locales/nl.ts`

## Public types (FeatureReturns)

| Type | What |
|---|---|
| `ReturnsReasons` (skeleton) | the reasons returns gives texts for (= `Fixtures/reasons.txt`; `printing.*` included) |
| `ReturnsCacheSchema` | `returns_cases`, `returns_summary`, `returns_lists` (JSON as received, for instant and offline read-only display) |
| `ReturnsStore` (`@MainActor @Observable`) | lists (`returns_case_list`, `filter=waiting` or `all`, newest first, paging with `after`, `list_restart`, newest copy by id), summary, case with its label, refresh on events |
| `ReturnsActions` | edit the note and the amount (changed fields only, emptied ones in `clear`), `setRefundReceived` and its undo, delete/restore, all with `If-Match` |
| `ReturnsFormat` | the words: a return's name (`name(of:)`: the note's first line that is not blank, else the title), a row's second line, money, days, the summary |
| `ReturnsPrinter` | implements LabelEditor's `LabelPrinting`: print with one `Idempotency-Key` per tap, the "recently printed" question with a new key, the printer's state (`printing_status_get`), all words |
| `ReturnsFeature` | `ThuisFeature` for key `returns`; `receive` refreshes on `returns.*` and `printing.job_updated`; `open(_:)` for `thuis://returns/case/<id>`; `open(notification:)` for `printing.*` |
| `ReturnsProblemTextProvider` | `ProblemTextProvider` for `ReturnsReasons.all` |
| `ReturnsTabRoot`, `ReturnsHomeCard`, `ReturnsFeatureViews` (app target) | the tab's root, the Home card, `ThuisFeatureViews` (no Account rows) |

FeatureReturns is linked by the share extension (for `ReturnsPrinter`): keep it extension-safe
(no `UIApplication.shared`; README, "Shared files").

## Screens

- **Returns tab**: the money card on top ("Money waiting", the amount, "from 3 returns · 1 more
  has no amount yet"; "Nothing is waiting." when nothing is), from `returns_summary_get` for the
  switcher's choice (with one space chosen, that space's own, below). Then a segmented "Show":
  **Waiting for a refund** (the default) or **All**, and the returns newest first. Each row: the
  name; under it the title when the note is the name, then "Not printed yet" or "Printed today",
  "Printed Fri 12 Dec"; at the end the amount when there is one and "Received" in green when the
  refund came. Pull to refresh. Empty: "No returns yet" with "Share a return label to Thuis or
  tap +." (All), or "Nothing is waiting for a refund" with "Returns whose refund you marked as
  received are under All." (Waiting).
- **Add**: "+" ("Import a label") opens label editor's `LabelImportFlow` (Files, Photos, camera,
  Paste); shown only when the person may write returns somewhere. A return always starts from a
  label; the share sheet and "Open in Thuis" start the same flow.
- **Case**: titled with the name; a header line "<title> · <space>" when the note is the name.
  Three sections:
  - **Label**: the preview (`returns_label_preview`, 1-bit 812x1218), the printer's state, Print
    (with the "Print again?" question), the last print, "Edit label" and "Add a new label".
    Without a label: "No label yet" and "Add a new label".
  - **Refund**: "Refund amount" (or "Not filled in"); "Mark refund as received", or "Refund
    received on Friday 12 December" with Undo. The words after: "The refund is marked as
    received." / "The refund is waiting again."
  - **Note**: the whole note, selectable; "Add a note" for someone who may edit, else "No note
    yet."
  - "More" (when `actions` holds `edit`): Edit, and Delete return.
- **Edit**: the note (at most 2000 characters) and the refund amount ("Like 59,95. Leave empty
  when you don’t know yet."); the body holds only the fields the person changed (`FieldChange`),
  emptied ones in `clear`; an untouched form sends nothing and closes.

The app never decides what a person may do: `ReturnsCase.actions` lists it (`edit`, `print`; []
for a viewer).

## Print

`ReturnsPrinter` (FeatureReturns), used by the case screen and, through `LabelPrinting`, by the
import flow in the app and the share extension:

- Before Print: `statusLine()` reads `printing_status_get` and words a printer that is not ready
  (`computer_off`: "The printer's computer is off. If it isn't back within 2 minutes, the label
  won't print.", `printer_off`, `not_set_up`); shown under the button and read again every 15
  seconds while the screen is open (`LabelPrinterCheck.interval`). Print stays enabled.
- A tap on Print reads the state once more. While it is `computer_off` or `printer_off` nothing is
  sent: `.printerOff`, "Print anyway?" with the same sentence; on yes, `printAnyway(caseID:)`
  sends it. The server never prints a label late: a job no print computer claims within two
  minutes expires, and one for a printer that is off fails at once (backend `CONVENTIONS.md`,
  printing). A state that cannot be read does not hold the print up.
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
  case of a notification's `job_id` through `returns_print_find` and opens it. Returns sends no
  notifications of its own.

## Strings

`native/returns.ts`, group `returns`: the list, the summary sentences (plural-aware), the case's
label, refund and note, the edit sheet, print and printer-state messages, and
`returns.problems.<reason>` for `ReturnsReasons.all` with their params. The console's English is
the reference (README "Strings" for the wording rules); Dutch is written for each. Money:
`Decimal` cents with the case's currency and `FormatStyle.Currency` in the person's locale; never
`Double`. Returns also reviews core's Privacy paragraph about return labels (names and addresses,
amounts).

## Tests

Unit (fixtures recorded as Dev Returns from a server of the backend with migration 4005; their
README says how): Waiting and All lists, paging by id, `list_restart` and
newest-copy-by-id, summary decoding and words, one space's summary (`space_id` sent, its own
figures, zeros outside the scope, switching never shows another choice's figures, old one-space
copies dropped), the cache migration `returns.3` (older rows go, `timeline_json` goes), the name
and a row's second line, edit sends only changed fields and clears emptied ones, the refund mark
and its undo with `If-Match`, 412 maps to "changed", `returns.too_long` lands on the note, print
key per tap, the confirm flow with a new key, `print_in_progress` retries the same key, event
refresh, `open(notification:)` for a printing kind through `returns_print_find` (and no
`returns.*` kind), every reason has a text (`reasons.txt` equality, in the skeleton). App-hosted:
the store and the actions against the demo answers. UI: print a return, mark the refund received
and undo it, delete and undo (from Home's card). Screenshots: list (Waiting and All), case
(waiting and received), edit sheet, Home card; light, dark, Dutch.

## Decisions (where the contract was silent)

- **Days are the household's.** Every `format: date` day is a Europe/Brussels calendar day
  (`ReturnsDay`): "today" and "yesterday" count Brussels days on any phone, as the server and the
  console do. The refund-received day is the server's today; the app never sends a day.
- **Words.** Days are written in the copy's language (`returns.dateLocale`: en_GB, nl_BE: "Fri
  18 Dec", another year adds " 2027"); the refund's day is written out ("Friday 12 December",
  "vrijdag 12 december"). Money in the phone's region with the case's currency. Totals in several
  currencies are joined with " + ".
- **One summary for one space.** With one space chosen in the switcher, the money card (the
  tab's and Home's) asks `returns_summary_get` with `space_id` (and no `scope`, as the list
  does) and shows that answer: the server counts it for that space alone. My spaces and All ask
  without `space_id`. A space the person cannot see answers zeros, "Nothing is waiting." The
  store keeps each summary with the selection it was asked for and shows it only under that
  selection, so switching never shows another choice's figures (the phone's copy for the new
  choice comes at once, then the server's); an answer for a choice the switcher has left only
  goes to the cache.
- **Reprint.** The app never decides that a label was printed recently: the server's 409
  `returns.recently_printed` is the question. Its sentence comes from `params.minutes` and
  `params.status`; without them, the plain "This label was printed a moment ago" text.
- **Cache.** `returns_cases` keeps each case's JSON and its label once opened; a copy is
  replaced only by a newer or equal `version`. `returns_lists` keeps every page shown (keys
  `waiting|<choice>` and `all|<choice>`), so offline shows what was seen, with "Last updated …".
  `returns_summary` keeps one summary per choice (`mine`, `all`, `space:<id>`). Migration
  `returns.3-print-and-refund` (build 20) empties the three tables, whose JSON of earlier builds
  no longer decodes, and drops `timeline_json`.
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
  server's words. Viewers see no "+", no More, no refund mark, no label buttons: `actions` has
  no `edit`.
- **Notices.** The answer to an action (and the list's Undo) is pinned above the list, never a
  row: a row scrolled away is neither seen nor read by VoiceOver. A refusal keeps the edit sheet
  open with what was typed; a 412 or 404 closes it and the case shows the latest.
- **The edit sheet keeps the case it opened on.** Its form, the prefilled amount and `If-Match`
  come from the copy the person opened it on (`ReturnsOpenSheet`, `ReturnsCaseForm.opened`),
  never from a newer copy an event brings while it is open. A change made meanwhile on another
  phone is then the 412 above, not overwritten by the sheet's older values.
- **Field refusals.** A 422 that names `notes` or `expected_amount_cents` in `params.field`
  (`ReturnsFormField`) shows its words under that field; other refusals stay one line at the
  bottom. The note takes at most the console's 2000 characters.
- **Demo mode** answers the summary, the list (waiting or all, newest first, `limit` and
  `after`), the six demo returns and their changes in memory (note, amount, the refund mark,
  delete and restore). The summary with `space_id` is the recording for the demo space (where
  every demo return is) and zeros for any other space. Debug launch arguments for screenshots
  and UI tests: `-returnsCase <id>`, `-returnsShow ask-again|edit|import|all`; in demo mode
  `-demoPrinter computer_off|printer_off|not_set_up` and `-demoPrintedRecently YES`.
- **Print again in the import flow.** Label editor's preview step answered "no" when its alert
  closed, before the "Print" button's task ran, so "Print again?" never printed; the alert's
  binding no longer answers (its buttons do).
