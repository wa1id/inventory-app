# Area: label editor (label import, share extension, crop editor, print step)

Getting a return label into Thuis (Open in Thuis, the share extension, Files, Photos, camera,
Paste), choosing exactly what prints on the 4x6 label, and printing it. Server contracts:
`backend/docs/contracts/returns.md` (import, labels, suggestions, templates) and `render.md`
(geometry); the console's editor (`backend/modules/returns/src/console/editor.rs`, words in
`strings.rs`) shows the intended behaviour and wording.

## Owns

- `Sources/LabelEditor/` (geometry, editor model, upload, `LabelPrinting`; no UI; tested on
  macOS), `Sources/LabelEditorUI/` (SwiftUI shared by the app and the extension),
  `Tests/LabelEditorTests/`
- `ShareExtension/` (the extension's code and Info.plist; its entitlements and privacy manifest
  are core's), the ThuisShare target's `settings`/`sources`/`dependencies` in `project.yml`
- `App/Screens/LabelImport/` (the app's hosts for the flow: document open, Photos, camera,
  Paste; and `Demo/`), `AppTests/LabelImport/`, `UITests/LabelImport/`
- the document types block in `App/Resources/Info.plist` (between core's markers)
- `scripts/strings/native/labelEditor.ts` and the `labelEditor` block of `locales/nl.ts`

## Public types

LabelEditor (the skeleton has `LabelRotation`, `LabelCrop`, `LabelEditorReasons`, `LabelPrinting`):

| Type | What |
|---|---|
| `LabelRotation` | 0/90/180/270 clockwise, `aspect` 2:3 upright, 3:2 turned |
| `LabelCrop` | `pageIndex`, `rect` (crop space), `rotation`, `shortSide`, `scalePercent` |
| `LabelEditorReasons` | the reasons label editor gives texts for (= `Fixtures/reasons.txt`) |
| `LabelPrinting`, `LabelPrintOutcome` | the print step's interface; returns' `ReturnsPrinter` implements it and owns its words |
| `LabelGeometry` | `fit(page:)` (the largest frame inside the page, upright for the page's shape, centred: the server's own fallback), `actualSize(page:rotation:)` (short side 288 pt, centred), `rotated(_:)` (+90 about the centre, same scale), clamps (short side 36-2880 pt), image crop space (72/203 pt per pixel) |
| `LabelEditorModel` (`@MainActor @Observable`) | the label (`returns_label_get`), current page, frame, warnings, dirty and moved state, Fit (below), save (`returns_label_crop_set` with `If-Match`), the "Remember" switch and its template |
| `LabelUploadPreparation`, `LabelUpload` | the bytes that go up: PDF, PNG and JPEG as they are; HEIC and other pictures (and a PNG/JPEG over 20 MiB) made into a JPEG through an ImageIO thumbnail of at most 4096 px; the name with the right extension; refusals (`empty`, `tooLarge`, `unsupported`, `unreadable`) worded as the server's `file_*` reasons |
| `LabelEditorAPI` | the operations the editor uses: `returns_case_import` (new case) and `returns_label_create` (new label for a case) with the raw body and `X-File-Name` (passed raw: the generated client percent-encodes it, so the wire equals `FileNameHeader.value(for:)`), label, case, crop (`If-Match`), suggestion, page and label previews, template; failures as `LabelEditorFailure` (`.problem`, `.offline`) |
| `LabelImportFlowModel` (`@MainActor @Observable`) | one import: `Start` (`.file(url, isInboxCopy:)`, `.data(_:fileName:)`, `.label(id:)`), `Target` (`.newCase(title:)`, `.newLabel(caseID:)`), the steps (space, upload, editor, preview), the print state, `finish()` (deletes the Inbox copy, returns the case id) |
| `LabelEditorContext` | what the flow needs: the API, the problem texts (registers `LabelEditorProblems`), the account (`ThuisAccount`), the remembered space, the page cache; `init(dependencies:)` in the app, `init(client:problemTexts:account:)` in the extension |
| `LabelEditorProblems` | the `ProblemTextProvider` for `LabelEditorReasons.all`; `register(in:)` is idempotent |
| `LabelPagePreviews` (actor) | the page pictures (8 at most, keyed by label, page and `max_px` rounded up to 256) and Fit's suggestions |
| `LabelImportAccount` | a `ThuisAccount` over one `/me` (the share extension's; `refreshMe` after a 403) |
| `LabelInbox` | "is this a copy in `Documents/Inbox`", and deleting only such a copy |
| `LabelEditorDevPrinter` (Debug only) | a `LabelPrinting` for the gallery and the extension until returns' `ReturnsPrinter` lands: one key per tap, `recently_printed` asked again, developer's words |

LabelEditorUI: `LabelImportFlow(flow:chooseAnother:finished:)` (space, upload, the editor, the
1-bit preview, **Print**, Done; `finished` gets the case id, nil when nothing was imported; put
it in a `NavigationStack`), `LabelCropEditor(labelID:context:printer:finished:)`,
`LabelPagePicker`, `.labelProminent` (a prominent button whose words read in dark mode too).

App target (`App/Screens/LabelImport/`): `LabelImportScreen(start:target:context:printer:finished:)`,
the sheet returns presents: `.choose` shows the sources (Files, Photos, camera, Paste) and then
the flow; `.file(url)` goes straight to the flow and deletes the file afterwards only when it is
an "Open in Thuis" copy in `Documents/Inbox`.

## Import

- **Sources**: "Open in Thuis" (document types below), the share extension, Files
  (`fileImporter`), Photos (`PhotosPicker`), camera (a photo of a paper label), and **Paste**
  (`PasteButton` accepting a PDF or an image on the clipboard, e.g. copied from Mail).
- **Space**: `NewThingSpace.resolve(permission: "returns.write", ...)` (core.md): the chosen
  space, else the remembered one, else the only writable one, else a small picker. No writable
  space: the import is not offered (in the extension: "You can't add returns. Ask the person who
  runs Thuis.").
- **Upload**: `POST /api/v1/returns/cases/import?space_id=&title=` with the raw PDF/PNG/JPEG,
  `Content-Type`, percent-encoded `X-File-Name`. HEIC (and any other image) is converted to JPEG
  first. A 200 with `already_imported: true`: "This file was uploaded before. This is its
  return." and continue with that case. File problems (`file_*`, `too_many_pages`,
  `page_too_large`, `upload_interrupted`) show their texts with "Choose another file".
- **Then** the editor opens on the label the server made, with its crop already chosen
  (`crop.source`: `suggested`, `template` or `person`).
- **Inbox**: a file that came through "Open in Thuis" is a copy in `Documents/Inbox`; the flow
  deletes it once its upload succeeded or the person cancelled. Core's router keeps it while the
  person signs in (core.md, "Routing").

## The editor

Shows the current page (`returns_label_page_preview?max_px=` sized to the screen, at most 2048)
and the 4x6 frame over it. Gestures: drag moves the frame; pinch scales it (aspect fixed); the
page scrolls/zooms only with two fingers outside the frame. Buttons ("Fit", "Actual size",
"Rotate", as the console):

- **Fit**: snaps to the label the server found on **this page**, frame **and** turn:
  `pages[i].suggested` when present, otherwise `GET
  /labels/{id}/pages/{i}/suggestion` (`returns_label_page_suggestion`: a page after the first
  four, a label a saved position placed, an older label, a page that could not be looked at;
  cached like the page preview). Its `reason` (`label_outline`, `content_bounds`, `whole_page`)
  may be shown as a hint. Only when that request fails (render busy, timeout, offline) does the
  editor fall back to `LabelGeometry.fit` and says "Couldn't look at this page. The frame fills
  it."
- **Actual size**: 100 % (288x432 pt, or 432x288 turned), centred on the current frame.
- **Rotate**: +90 clockwise about the frame's centre, same scale.
- **Pages**: a page strip when there is more than one page; choosing a page fits on it (as Fit).
- **Scale**: shows `scale_percent`; for a PDF under 90 % it turns orange with "Smaller than
  actual size. The barcode may not scan."; for an image, `low_resolution` (below 812 source
  pixels across the short side) warns "The picture may print blurry". `extends_beyond_page` and
  `blank` from `warnings` show too.
- **Remember** (shown when the case has a shop; as the console's editor): a switch "Remember this
  position for <shop>", or "Replace the saved position for <shop>" when `shop_has_position`,
  with "<shop> has a saved position for labels like this one." under it then. **On by default**
  when `!shop_has_position || at_shop_position`, off otherwise. Without a shop: "Add the shop to
  this return to remember the position for its next label." and no switch.
- **Next**: when the frame changed, `returns_label_crop_set` `{page_index, rect, rotation}` with
  `If-Match` (412: reload and keep the person's frame on top for them to save again). Then, with
  the switch on, `returns_template_create {label_id, replace_shop_positions: true}` (the name
  defaults to the shop's) **unless** the frame did not move and `at_shop_position`. Then the
  1-bit preview (`returns_label_preview`): "This is exactly what prints."

All geometry is in crop space (points, origin top-left, y down), exactly as render.md; views
convert at the edge. The editor never computes what prints: the server renders; the editor only
chooses the frame.

## Print step

After the preview, the flow shows **Print** when `ReturnsCase.actions` contains `print` (the
case's actions come with the import and the label responses' case), with
`LabelPrinting.statusLine()` under it, and **Done**. Print calls `print(caseID:)` and shows the
outcome: `.sent` (the message, then Done closes), `.askAgain` (a confirmation with the question
and detail; yes calls `printAgain(caseID:)`), `.failed` (the message; Print stays). The flow never
builds a print request itself; the host passes returns' `ReturnsPrinter`.

In the app, Done of a new import opens the case on the Returns tab (the flow reports the case id;
returns' tab root navigates). From the case screen ("Edit label", "Add a new label"), Done
returns to the case.

## Share extension (ThuisShare)

- Activation: one PDF or one image (skeleton Info.plist). Display name "Thuis",
  `CFBundleLocalizations` en and nl (in the skeleton).
- Session: reads the stored `ThuisSession` from the shared Keychain group and talks to **its
  origin** (sign-in.md, "Session sharing"); no session, a foreign origin, or a 401: "Open Thuis to
  sign in." and a button that closes.
- Flow: `/me` for the spaces and rights, then the same `LabelImportFlow` in a
  `UIHostingController`, with `ReturnsPrinter` from FeatureReturns, so the person positions **and
  prints** without leaving Mail; Done closes the extension. It holds no cache.
- Memory: extensions are limited (about 120 MB): never decode a whole PDF page at full size;
  use the server's previews; convert HEIC with ImageIO thumbnails at most 4096 px. The shared
  file is taken as a file (`loadFileRepresentation`, copied into the extension's temporary
  folder), never as bytes: the import reads it as it reads a file from Files (a file over 80 MB
  refused from its size, the rest mapped, a PDF over 20 MB refused before upload).
- `APPLICATION_EXTENSION_API_ONLY = YES`: nothing in LabelEditor, LabelEditorUI, FeatureReturns,
  AppCore or ThuisAPI may use `UIApplication.shared` or other extension-unsafe API.

## Document types (Info.plist, between core's markers)

`CFBundleDocumentTypes`: one entry "Return label" with `LSItemContentTypes` `com.adobe.pdf`,
`public.png`, `public.jpeg`, `public.heic`, `CFBundleTypeRole` `Viewer`, `LSHandlerRank`
`Alternate` (Thuis offers itself, never becomes the default viewer); and
`LSSupportsOpeningDocumentsInPlace` = `NO`. The app receives a copy as a file URL; core's router
hands it to `LabelImportFlow`.

## Strings

`native/labelEditor.ts`, group `labelEditor`: import, Paste, editor buttons and hints, warnings,
the Remember switch's lines, the Fit fallback, the print step's frame (the print messages
themselves are returns'), extension messages, `labelEditor.problems.<reason>` for
`LabelEditorReasons.all`. Console English as the reference; plain words ("Print", "Fit",
"Actual size", "Rotate"; never "crop space", "points", "Zebra").

## Tests

Unit (LabelEditorTests): `LabelGeometry` against render.md's examples (fit on A4 portrait and
landscape, upright for the shape; actual size; rotate keeps the centre and scale; clamps; image
crop space at 203 dpi), `scalePercent`, Fit using `suggested`, then the suggestion endpoint (rect
and rotation taken as they are), then the local fallback only on failure; the Remember switch's
default for the four combinations of `shop_has_position` and `at_shop_position`, and when Next
posts a template; the model's save with `If-Match` and 412; upload building (HEIC to JPEG,
percent-encoded `X-File-Name`, `already_imported`); the print step against a fake
`LabelPrinting` (sent, ask again, failed). App-hosted: "Open in Thuis" for a PDF hands the file to
the flow and deletes the Inbox copy afterwards. UI: import, Fit, Rotate, Next, Print. The
extension: one UI test sharing a PDF from Files (if the simulator allows; else a device check in
release.md). Screenshots: editor on a PDF and a photo, warnings, the Remember switch, the print
step; light, dark, Dutch.

## Decisions (label editor, build 19)

- **Wiring through returns.** Core shows the label import only through returns'
  `ThuisFeatureViews.importLabel(_:finished:)`, and `ReturnsFeatureEntry.entry` is nil until
  returns lands, so in build 19 before returns merges there is no in-app route to the flow. What
  returns does (everything else is here):
  - `importLabel(file, finished:)`: `AnyView(LabelImportScreen(start: .file(file), context:
    LabelEditorContext(dependencies: deps), printer: printer) { caseID in finished(); /* open
    caseID on the Returns tab when not nil */ })`.
  - "+" > "Import a label": `LabelImportScreen(context:printer:finished:)`; the Returns list's
    drop target: `LabelImportScreen(start: .file(url), ...)`; "Add a new label":
    `LabelImportScreen(target: .newLabel(caseID: id), ...)`; "Edit label":
    `NavigationStack { LabelCropEditor(labelID:context:printer:finished:) }` in a sheet.
  - `ReturnsFeature.make` calls `LabelEditorProblems.register(in: deps.problemTexts)` (core's
    registry test needs every label editor reason claimed once returns is no stand-in;
    `LabelEditorContext` registers too, idempotently, but only once a flow opens).
  - `ReturnsFeatureEntry.demoResponder` chains `LabelImportDemoResponder()` after its own (it
    answers only the label editor's operations and printing status/print).
  - `ShareExtension/ShareExtensionPrinter.swift`: returns replaces its body with its
    `ReturnsPrinter` (the file says so); until then Debug uses `LabelEditorDevPrinter` and
    Release offers no Print (the flow ends at the preview with Done).
- **Space.** `NewThingSpace.resolve(permission: "returns.write", ...)` with the remembered space
  under `thuis.returns.newCaseSpace.<userID>` (`LabelSpaceMemory.key`; returns' "Without a label"
  should use the same key so both remember one choice). An admin may write everywhere (core's
  `mayWrite`), so the picker lists every space for them. The extension remembers in its own
  defaults (no app group).
- **Upload.** PDF, PNG and JPEG are sent as they are (the server sniffs; `Content-Type` is the
  generated client's `application/octet-stream`). A file over 80 MB is refused before it is read.
  "Uploaded before" (`already_imported`) is a notice over the editor, not a step.
- **After the upload** a Cancel or Done always reports the case id: the return exists then.
  Cancel in the editor with an unsaved frame asks "Leave without saving the frame?".
- **Fit** sizes nothing itself when the server answers: `pages[i].suggested`, else the
  suggestion (cached per label and page), else `LabelGeometry.fit` with the fallback line. A
  late answer after another edit is dropped. Choosing a page fits on it.
- **412 on save**: the label is reloaded, the person's frame stays, "This label changed on
  another device. Your frame is still here: tap Next to save it."
- **Remember**: after a template, the label is read again so a second Next does not post another.
- **The page**: `max_px` is the canvas's long side x 1.5 (room to zoom) x the screen scale,
  rounded up to 256, at most 2048; thumbnails 192 px. A cached larger picture is reused only up to
  twice the size asked (the extension's memory).
- **Gestures** (UIKit recognisers through `UIGestureRecognizerRepresentable`): one finger on the
  frame moves it (its centre stays on the page); a pinch on the frame scales it; two fingers
  outside the frame move the page, a pinch outside zooms it (up to 6x, "Show the whole page"
  resets). VoiceOver: the frame is one adjustable element (swipe up/down: print size) with
  actions to move it.
- **Print step**: the 1-bit preview is drawn without smoothing at 2:3; Print shows when a printer
  is given and the case's actions hold `print`.
- **Share extension**: the session must be production's (Debug: or a development origin), else
  "Open Thuis to sign in."; a 401 at `/me` or later: "Open Thuis to sign in again.", the Keychain
  item is never touched; not exactly one PDF or picture: "Share one PDF or one picture of a
  return label."; offline (no answer at all): core's "Needs internet" with Try again; any other
  answer to `/me` (a server restarting, 502, 403): that answer's words from the problem texts,
  with Try again (`LabelShare.stop`). The copy of the shared file goes when the extension closes.
- **Warning colour**: the print size and its scale warnings are drawn in a dark orange in light
  mode (`LabelEditorColor.warning`, 5.8:1 on white, over 5:1 on the grouped background; the
  system orange is about 2.2:1) and a light one in dark mode, as returns' warning words.
- **Debug gallery** `-gallery labelImport -galleryPage n` (0 sources, 1 PDF, 2 picture, 3 two
  pages uploaded before, 4 preview, 5 space question, 6 unusable file, 7 printed): against the
  demo answers, or the dev server with `-thuisOrigin` and `-thuisDevSession` (each PDF page then
  uploads a new copy, so a new return in that person's space; page 7 prints a ZPL file).
- **If-Match** went out percent-encoded (`%221%22`, refused with 422): fixed for every area in
  core's `ThuisHeadersMiddleware` (`If-Match`/`If-None-Match` sent as given).

### Tests as built

Unit (LabelEditorTests, recorded from the dev server): geometry, upload, problems, the editor
model (Fit order, Remember's four cases and the template rule, save with `If-Match` and 412), the
flow (space, upload, already imported, file problems, Inbox, print outcomes with a test printer).
App-hosted (`AppTests/LabelImport`): the document types, "Open in Thuis" hands a PDF to the flow
and the Inbox copy goes once uploaded (and on cancel; other files stay), the demo answers carry an
import to a print, the extension is embedded with its activation rule. UI (`UITests/LabelImport`):
import, Rotate, Fit, Next, Print against the demo answers and, with `THUIS_DEV_TOKEN`, the dev
server (a ZPL file lands in `~/thuis-dev/prints/`); drag and pinch on the frame; the sources;
an unusable file. The share extension is not driven in the simulator (the share sheet is another
process): **device check** for build 19: in Mail or Files share a PDF label to Thuis, position
it, Print, Done; signed out: "Open Thuis to sign in."
