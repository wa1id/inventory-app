# Migration: the first launch of build 19 for a Voorraad user

Owner: inventory (the import offer, the legacy data), with core (the first-run screens). Rule:
**nothing on the phone is deleted or changed by build 19.** Every legacy file and Keychain item
stays as build 18 left it; build 19 only reads them.

## What a Voorraad phone may hold

| What | Where (build 18) | Build 19 |
|---|---|---|
| The local inventory (standalone phones) | `Documents/SQLite/inventory.db` (GRDB, Expo-compatible) | opened **read-only** for the import offer; never migrated, never written |
| Photos and thumbnails | the image store under `Documents/` (`ImageStore`, `PhotoPathResolver`) | read for the photo upload after an import |
| Backup to the Cloudflare Worker (R2) and its recovery code | Keychain (`RecoveryCodeStore`) | the Worker client is retired; the code stays in the Keychain and Account shows it ("Your old backup code") so the admin can run `thuis admin inventory import-r2-backup` for a lost phone |
| A household pairing (household server) and its shadow copy | Keychain (`HouseholdSessionStore`) and the shadow tables | the household client is retired; the household's data reaches Thuis through the admin's `thuis admin inventory import-household`, not from phones |
| Preferences (onboarding done, last tab, ...) | UserDefaults | kept; the ones that no longer apply are ignored |

## The first launch

1. Build 19 starts, finds no Thuis session: the sign-in screen (sign-in.md), with "Your inventory
   on this phone is safe. You can add it to Thuis after signing in." when the legacy database
   holds any live row (a count query, read-only).
2. After the first sign-in, if the legacy database has live rows and this phone has not imported
   them yet (`thuis.import.<user id>` flag in UserDefaults), the **import offer** sheet:
   - "Add what's on this phone to Thuis" with the counts (places, boxes, items, photos);
   - a space picker, the personal space selected (or the shared space called "Home" when the
     phone was paired with a household: its rows are the household's, see below);
   - "Add to Thuis" and "Not now". "Not now" keeps the offer in Account ("Add this phone's
     inventory") until done; it is never offered to a second person on the same phone without
     them choosing it there.
3. **Add to Thuis**: build `InventoryImportBundle` from the legacy database with the existing
   `HouseholdDump` code (the build 18 "copy into household" dump, in snake_case with RFC 3339 times,
   string ids so `drop-zone-space`/`drop-zone` pass), at most 16 MiB and 20 000 rows per bundle
   (split by place when larger, parents before children), `POST /api/v1/inventory/imports`.
4. Then each photo in `photos_awaiting_content`: `PUT /photos/{id}/content` (full picture, at most
   10 MiB) and `PUT /photos/{id}/thumbnail` (320 px, at most 1 MiB), both idempotent; the progress
   survives the app being closed (a list in the cache, resumed at the next launch).
5. Show the report in plain words: "Added 214 items, 31 boxes and 9 places. 3 boxes got new label
   codes because their codes were taken." (`short_codes_changed`, each listed with its new code),
   and skipped rows by reason. Then sync.
6. The import is idempotent: if anything fails half-way, "Try again" re-sends the same bundle and
   uploads only what is still missing. The flag is set only after the photos are done.

## Paired phones (household server)

A phone paired with the household server holds a shadow of the household's data, not its own.
The admin imports the household once on the server (`import-household`) before people update to
build 19 (release.md, "Before upload"). On such a phone the offer covers only rows the household
server never confirmed (the shadow's pending writes, if any); when there are none, no offer is
shown. The household session in the Keychain is left alone (it expires on its own).

## What is retired from the runtime path (inventory)

The household client and shadow, the Worker backup (`SyncCoordinator` backup, photo sync),
Vercel recognition, pairing and the onboarding's "join your household" flow stop being created
by the composition root. Their code stays one release (build 19) where the import needs it
(`HouseholdDump`, the legacy `DatabaseStore` opened read-only, `ImageStore`); the rest, with its
tests, is deleted in the same change that stops using it. Build 20 deletes the remaining legacy
code once the import offer has been in use.

## Tests (inventory)

App-hosted: a build 18 database fixture (the existing parity fixtures) opened read-only produces
the expected bundle; the file's bytes are unchanged after the offer (SHA-256 before and after);
the Keychain items are still there after sign-in and sign-out; a re-run after a failure sends the
same bundle and only the missing photos.
