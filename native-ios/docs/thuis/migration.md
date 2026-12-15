# Migration: the first launch of build 19 for a Voorraad user

Owner: inventory (the import offer, the legacy data), with core (the first-run screens and the
cut-over runbook in release.md). Rule: **nothing on the phone is deleted or changed by build 19.**
Every legacy file and Keychain item stays as build 18 left it; build 19 only reads them.

## What a Voorraad phone may hold

| What | Where (build 18) | Build 19 |
|---|---|---|
| The local inventory | `Documents/SQLite/inventory.db` (GRDB, Expo-compatible, `user_version` 7) | opened **read-only** for the import offer; never migrated, never written |
| A paired phone's database | the same file: the phone's own rows from before it joined **and** a shadow of the household's rows (same tables, household ids, no marker telling them apart; spec 04 §7, §11) | the import offer, aimed at Home (below) |
| Photos and thumbnails | the image store under `Documents/` (`ImageStore`, `PhotoPathResolver`); a phone restored from the Worker backup or mirroring the household has rows whose `uri` is `r2:...` with no local file | read for the photo upload after an import; `r2:` rows are reported, not uploaded |
| Backup to the Cloudflare Worker (R2) and its recovery code | Keychain (`RecoveryCodeStore`) | the Worker client is retired; the code stays in the Keychain and Account shows it ("Your old backup code") so the admin can run `thuis admin inventory import-r2-backup` with it |
| A household pairing and its session | Keychain (`HouseholdSessionStore`), UserDefaults `household.joinedBefore.v1`, `household.importOffer.v1` | the household client is retired; these are only read, to know the phone was paired and whether build 18's own copy offer was still open |
| Preferences (onboarding done, last tab, ...) | UserDefaults | kept; the ones that no longer apply are ignored |

A phone that never ran the native app (an Expo build, `user_version` < 7) has an older schema.
Build 19 never migrates the file in place: it copies `inventory.db` (and `-wal`, `-shm`) to a
private temporary folder, runs the existing migrations on the **copy**, reads the copy, and
deletes the copy afterwards.

## The first launch

1. Build 19 starts, finds no Thuis session: the sign-in screen (sign-in.md), with "Your inventory
   on this phone is safe. You can add it to Thuis after signing in." when the legacy database
   holds any live row (a count query, read-only).
2. After the first sign-in, if the legacy database has live rows and this person has not
   finished an import from this phone (`thuis.import.<user id>.done` in UserDefaults), the
   **import offer** sheet:
   - "Add what's on this phone to Thuis" with the counts (places, boxes, items, photos);
   - the target space (below);
   - "Add to Thuis" and "Not now". "Not now" keeps the offer in Account ("Add this phone's
     inventory") until done; it is never offered to a second person on the same phone without
     them choosing it there.
3. **Add to Thuis**: read the legacy database with the existing collector
   (`HouseholdDumpCollector` in InventoryServices, producing InventoryNetwork's `HouseholdDump`:
   build 18's "copy into household" dump; FeatureInventory depends on both in the skeleton) and
   **map** it to the generated
   `InventoryImportBundle`: the dump is camelCase with `Int64` millisecond times and calls places
   `spaces`; the bundle is snake_case with RFC 3339 times, `places`, `place_id`, `format: 1`,
   string ids (so `drop-zone-space` and `drop-zone` pass), `name`, `category` and `notes` as they
   are, and no `search_text`. At most 16 MiB and 20 000 rows per bundle: when larger, split by
   place (parents before children), and **repeat in each bundle every tag its `item_tags` use**
   (a bundle's item tags may only refer to tags in the same bundle). `POST
   /api/v1/inventory/imports` for each.
4. Then each photo in `photos_awaiting_content` whose file is on the phone:
   `PUT /photos/{id}/content` (full picture, at most 10 MiB) and `PUT /photos/{id}/thumbnail`
   (320 px, at most 1 MiB), both idempotent; the progress survives the app being closed (a list
   in the person's `localDataDirectory`). The run asks iOS for background time, so a short lock
   does not stop it; a run that was cut off anyway (the app killed in the background) is resumed
   at the next launch: the sheet opens on its own and adds to the same space again, sending only
   what is still missing. Photos whose row says `r2:` or whose file is missing are not uploaded
   and are counted for the report. A photo the server refuses, or whose file is empty or over
   10 MiB, is left out and counted ("couldn't be added: … damaged or too large"); it never stops
   the photos after it, and Try again does not send it again.
5. Show the report in plain words: "Added 214 items, 31 boxes and 9 places. 3 boxes got new label
   codes because their codes were taken." (`short_codes_changed`, each listed with its new code);
   rows not added, grouped by reason in words (`elsewhere`: "already in another space",
   `deleted`: "deleted in Thuis since", `parent_missing`, `invalid`, `token_in_use`,
   `container_has_label`), each with its name when the phone has one; and "12 photos aren't on
   this phone. They may be in your old backup: ask the person who runs Thuis to bring them over."
   when any were skipped in step 4 (Account then shows the old backup code). Then sync.
6. The import is idempotent: if anything fails half-way, "Try again" re-sends the same bundles
   and uploads only what is still missing. The done flag is set only after the photos are done
   (missing ones excepted).
7. A legacy database that cannot be read (locked, damaged) is not "nothing to add": the sheet
   says it could not be read, that nothing was changed, and offers Try again (the Account row
   stays). When no space can be chosen (a paired phone without write access to Home, a viewer
   everywhere), the sheet says why instead of a disabled Add.

## Which space

- **A standalone phone** (never paired): a picker of the spaces the person may write inventory in
  (`Me.writableSpaces(for: "inventory.write")`), their personal space selected.
- **A paired phone** (a household session in the Keychain or `household.joinedBefore.v1` set):
  the target is the shared space named **Home** (the one `import-household --space home` used),
  fixed, with the words "This phone shared the household's inventory, so it goes to Home." The
  household's rows in the database are Home's rows under the same ids, so in Home they come out
  `unchanged` (or `updated` only when the phone's copy is newer) whether `import-household` ran
  before or after; anywhere else they would be refused as `elsewhere` or, before the household
  import, land in a personal space. The phone's own rows from before it joined go to Home too,
  which is what build 18 offered ("copy into the household"). When `household.importOffer.v1` was
  cleared by "Not needed" in build 18, the offer still appears (the person may now want it), and
  "Not now" is a fine answer; items can later be moved to the personal space. No Home space, or
  the person may not write there: the standalone picker, without the personal space.
- The report says how many rows were already there (`unchanged`) so a paired person sees why
  "nothing new" was added.

## What is retired from the runtime path (inventory)

The household client and shadow, the Worker backup (`SyncCoordinator` backup, photo sync),
Vercel recognition, pairing, the removed-phone overlay and the onboarding's "join your
household" flow stop being created by the composition root. Their code stays one release
(build 19) where the import needs it (`HouseholdDump`, the legacy `DatabaseStore` opened
read-only, the migrations for the copy, `ImageStore`, `RecoveryCodeStore` read-only, the household
session store read-only); the rest, with its tests, is deleted in the same change that stops
using it. That deletion is done in build 19: docs/thuis/inventory.md ("Retired") lists what
went. Build 20 deletes the remaining legacy code once the import offer has been in use.

## Tests (inventory)

Package: the build 18 fixture database (the existing parity fixtures) maps to the expected
bundles (camelCase/ms -> snake_case/RFC 3339, drop-zone ids, tags repeated per split bundle);
a `user_version` 5 fixture is read through a migrated copy. App-hosted: the file's bytes are
unchanged after the offer (SHA-256 before and after, `-wal` and `-shm` too); the Keychain items
are still there after sign-in and sign-out; a re-run after a failure sends the same bundles and
only the missing photos; a paired phone's offer targets Home; the report counts `r2:` photos.
