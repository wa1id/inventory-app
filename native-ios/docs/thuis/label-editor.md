# Area: label editor (label import, share extension, crop editor)

Getting a return label into Thuis (Open in Thuis, the share extension, Files, Photos, camera) and
choosing exactly what prints on the 4x6 label. Server contracts: `backend/docs/contracts/
returns.md` (import, labels, templates) and `render.md` (geometry); the console's editor
(`backend/modules/returns/src/console/editor.rs`) shows the intended behaviour and wording.

## Owns

- `Sources/LabelEditor/` (geometry, editor model, upload; no UI; tested on macOS),
  `Sources/LabelEditorUI/` (SwiftUI shared by the app and the extension), `Tests/LabelEditorTests/`
- `ShareExtension/` (the extension's code and Info.plist; its entitlements are core's), the
  ThuisShare target's `settings`/`sources`/`dependencies` in `project.yml`
- `App/Screens/LabelImport/` (the app's hosts for the flow: document open, Photos, camera)
- the document types block in `App/Resources/Info.plist` (between core's markers)
- `scripts/strings/native/labelEditor.ts` and the `labelEditor` block of `locales/nl.ts`

## Public types

LabelEditor (skeleton has the first three):

| Type | What |
|---|---|
| `LabelRotation` | 0/90/180/270 clockwise, `aspect` 2:3 upright, 3:2 turned |
| `LabelCrop` | `pageIndex`, `rect` (crop space), `rotation`, `shortSide`, `scalePercent` |
| `LabelEditorReasons` | the reasons label editor gives texts for |
| `LabelGeometry` | `fit(page:rotation:)` (largest frame of the aspect inside the page, centred), `actualSize(page:rotation:)` (short side 288 pt, centred), `rotated(_:)` (+90 about the centre, same scale), clamps (short side 36-2880 pt), image crop space (72/203 pt per pixel) |
| `LabelEditorModel` (`@MainActor @Observable`) | the label (`returns_label_get`), current page, frame, warnings, dirty state, save (`returns_label_crop_set` with `If-Match`), templates |
| `LabelUploader` | `returns_case_import` (new case) and `returns_label_create` (new label for a case): raw body, `X-File-Name`, HEIC converted to JPEG first, at most 20 MiB |

LabelEditorUI: `LabelImportFlow` (file or image in: upload, then the editor, then done; reports the
case id), `LabelCropEditor(labelID:)`, `LabelPagePicker`.

## Import

- **Sources**: "Open in Thuis" (document types below), the share extension, Files
  (`fileImporter`), Photos (`PhotosPicker`), camera (a photo of a paper label).
- **Upload**: `POST /api/v1/returns/cases/import?space_id=&title=` with the raw PDF/PNG/JPEG,
  `Content-Type`, `X-File-Name`. HEIC (and any other image) is converted to JPEG first. The space
  is the switcher's space, or a picker when it is "All"/"Mine" and the person has several. A 200
  with `already_imported: true`: "This file was uploaded before. This is its return." and open
  that case. File problems (`file_*`, `too_many_pages`, `page_too_large`, `upload_interrupted`)
  show their texts with "Choose another file".
- **Then** the editor opens on the label the server made, with its crop already chosen
  (`crop.source`: `suggested`, `template` or `person`).

## The editor

Shows the current page (`returns_label_page_preview?max_px=` sized to the screen, at most 2048)
and the 4x6 frame over it. Gestures: drag moves the frame; pinch scales it (aspect fixed); the
page scrolls/zooms only with two fingers outside the frame. Buttons:

- **Fit**: snaps to `pages[i].suggested` when there is one (the label the server found;
  `suggestion_reason` `label_outline`, `content_bounds` or `whole_page`), else the largest frame
  in the page, centred.
- **Actual size**: 100 % (288x432 pt, or 432x288 turned), centred on the current frame.
- **Rotate**: +90 clockwise about the frame's centre, same scale.
- **Pages**: a page strip when there is more than one page; choosing a page fits on it.
- **Scale**: shows `scale_percent`; for a PDF under 90 % it turns orange with "Smaller than
  actual size"; for an image, `low_resolution` (below 812 source pixels across the short side)
  warns "The picture may print blurry". `extends_beyond_page` and `blank` from `warnings` show too.
- **Save**: `returns_label_crop_set` `{page_index, rect, rotation}` with `If-Match`; then the
  1-bit preview (`returns_label_preview`) "This is exactly what prints." 412: reload and keep the
  person's frame on top for them to save again.
- **"Remember this position for <shop>"** (shown when the case has a shop): a toggle at save;
  on, `returns_template_create {label_id, shop_name?, replace_shop_positions}` so the shop's next
  label opens with this frame. `shop_has_position` on the label says one exists already ("Update
  the position for <shop>").

All geometry is in crop space (points, origin top-left, y down), exactly as render.md; views
convert at the edge. The editor never computes what prints: the server renders; the editor only
chooses the frame.

## Share extension (ThuisShare)

- Activation: one PDF or one image (skeleton Info.plist). Display name "Thuis".
- Session: reads the token from the shared Keychain group (sign-in.md, "Session sharing"); no
  session or a 401: "Open Thuis to sign in." and a button that closes.
- Flow: the same `LabelImportFlow` in a `UIHostingController`, then "Done" closes the extension.
  It holds no cache: it calls `/me` for the spaces and the label endpoints directly.
- Memory: extensions are limited (about 120 MB): never decode a whole PDF page at full size;
  use the server's previews; convert HEIC with ImageIO thumbnails at most 4096 px.
- `APPLICATION_EXTENSION_API_ONLY = YES`: nothing in LabelEditor, LabelEditorUI, AppCore or
  ThuisAPI may use `UIApplication.shared` or other extension-unsafe API.

## Document types (Info.plist, between core's markers)

`CFBundleDocumentTypes`: one entry "Return label" with `LSItemContentTypes` `com.adobe.pdf`,
`public.png`, `public.jpeg`, `public.heic`, `CFBundleTypeRole` `Viewer`, `LSHandlerRank`
`Alternate` (Thuis offers itself, never becomes the default viewer); and
`LSSupportsOpeningDocumentsInPlace` = `NO`. The app receives a copy as a file URL; core's router
hands it to `LabelImportFlow`.

## Strings

`native/labelEditor.ts`, group `labelEditor`: import, editor buttons and hints, warnings,
"Remember this position for <shop>", extension messages, `labelEditor.problems.<reason>` for
`LabelEditorReasons.all`. Console English as the reference; plain words ("Print", "Fit",
"Actual size", "Rotate"; never "crop space", "points", "Zebra").

## Tests

Unit (LabelEditorTests): `LabelGeometry` against render.md's examples (fit on A4 portrait and
landscape, both rotations; actual size; rotate keeps the centre and scale; clamps; image crop
space at 203 dpi), `scalePercent`, the model's save with `If-Match` and 412, Fit using
`suggested`, templates, upload building (HEIC to JPEG, `X-File-Name`, `already_imported`).
App-hosted: "Open in Thuis" for a PDF hands the file to the flow. UI: Fit, Rotate, save. The
extension: one UI test sharing a PDF from Files (if the simulator allows; else a device check in
release.md). Screenshots: editor on a PDF and a photo, warnings, light, dark, Dutch.
