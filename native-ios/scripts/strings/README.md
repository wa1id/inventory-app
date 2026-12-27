# strings: the String Catalog generator

`generate.mjs` turns the copy in `i18n/strings.ts` (and the relative-time
wording in `i18n/format.ts`), plus the native-only copy in `native/<area>.ts`,
into the native app's String Catalog and its typed accessors. `i18n/strings.ts`
and `i18n/format.ts` are the React Native app's `src/i18n` files, moved here
when that app was removed from the repository; `strings.ts` still holds every
key the React Native app had (DECISIONS U9). Re-run the script whenever one of
these files changes and commit the outputs.

```sh
# Once per checkout (node_modules is gitignored): the TypeScript compiler, the only dependency.
(cd native-ios/scripts/strings && npm ci)

node native-ios/scripts/strings/generate.mjs              # write the outputs
node native-ios/scripts/strings/generate.mjs --check      # exit 1 if any output is stale
node native-ios/scripts/strings/generate.mjs --validate   # build and verify everything, write nothing
node native-ios/scripts/strings/check.mjs                 # the strictness check (below); --unused lists unread keys
node --test 'native-ios/scripts/strings/*.test.mjs'       # the generator's, the check's and format.ts's tests
(cd native-ios/scripts/strings && npm run typecheck)       # tsc over i18n/, native/ and locales/
```

## Translations (`locales/<code>.ts`)

The app ships in English and Dutch. A translation is one file, `locales/nl.ts`, that holds
the whole merged tree again (every `strings.ts` entry and every `native/<area>.ts` entry) at
the same paths, with the same parameter names and types. It imports nothing: its plural and
list helpers are its own, because they follow its grammar. Beside `strings` it exports
`format`: the relative-time wording (`format.ago.*`) and `dateLocale`, the locale
`Format.longDate` writes dates in (`nl_NL`).

- **Adding or changing English copy means changing `locales/nl.ts` in the same commit.** The
  script stops on a path that is missing, extra or shaped differently (text, list, lookup
  map, function signature), and names it.
- Each translated function is derived the way the English one is (same `PLANS`, same fixed
  arguments) and checked against itself over the test arguments. It is derived against the
  arguments the English accessor passes, so every specifier is positional where it has to be
  (`%2$@`), and a translation may reorder, repeat or leave out arguments. It may not show an
  argument English does not, or change one (only the two type-name functions lower-case
  theirs, as in English). A count may change the wording only between 1 and everything else,
  which is all Dutch needs; a language with more plural forms needs more than this.
- Nothing changes in Swift for a language: the same accessor reads the same key and
  Foundation picks the `nl` value. The English fallback is still what `swift test` sees.
- Wording rules are at the top of `locales/nl.ts` (informal, and the fixed words for space,
  container, drop zone and so on).
- The strings of Info.plist (the app name, the two usage strings, the Quick Snap title) are
  translated by hand in `App/Resources/InfoPlist.xcstrings`.
- Another language: add `locales/<code>.ts`, its `<code>` to `CFBundleLocalizations` in
  Info.plist and to `InfoPlist.xcstrings`, and a test like the Dutch ones.

What stays English in a Dutch app: names a person typed, the `'Home'` and `'This phone'`
fallbacks (DECISIONS U9), and the home server's desk page.

## Strictness check (`check.mjs`)

Run it before committing anything that touches copy or `App/`. It fails when:

- an output of `generate.mjs` is stale (`--check`);
- an `L10n.…` chain in `App/` names a member that does not exist. That covers backtick-escaped
  members and `typealias Copy = L10n.Privacy` / `let names = L10n.X.Y.self` aliases. The members
  come from the accessor manifest `generate.mjs --manifest <file>` writes;
- `App/` hard-codes user-facing copy: a string literal with letters as the title of `Text`,
  `Label`, `Button` or another titled stock control, in `.navigationTitle`,
  `.accessibilityLabel/Hint/Value`, `.accessibilityAction(named:)`, `.help`, `.alert`,
  `.confirmationDialog` or `.badge`, as a `prompt:`, or as a copy argument of our components
  (`label:`, `title:`, `message:`, `hint:`, `placeholder:`, …). The whole argument is read, so
  `Text(on ? "On" : L10n.X.off)`, `Text(name ?? "Untitled")` and `Text("Hi " + name)` fail too,
  and a modifier counts wherever it is chained (`content.accessibilityHint("…")`);
- `String(localized:)`, `LocalizedStringKey`, `LocalizedStringResource`, `NSLocalizedString` or
  `L10nRuntime` appear outside InventoryStrings (in `App/` or the package).

Exempt: `#if DEBUG` code (galleries, demos), `#Preview` bodies (Release builds drop them),
`Text(verbatim:)` data, reverse-DNS labels such as queue names, and a line that ends with
`// l10n-ok: <reason>`. `--unused` also lists the catalog keys no native code reads. They stay in
the catalog while `strings.ts` keeps every key the React Native app had; `docs/RELEASE.md` §14
explains each one.

## Native-only copy (`native/<area>.ts`)

Copy for states only the native app has (a corrected search, the import offer,
anything RN never showed) never goes into `strings.ts`. Each
screen area writes it in its own file, named after the area: `home.ts`,
`account.ts`, `labels.ts`, `places.ts`, `item.ts`, `add.ts` or `capture.ts`.
A file is shaped like `strings.ts`, may import `plural` and `sentenceList`
from `@/i18n/format` (that is `i18n/format.ts`), and is merged into the same tree at its own
paths:

```ts
// native/home.ts
export const strings = {
  home: {
    dropZone: {
      /** Doc comments become the catalog comment and the Swift doc. */
      bodyOne: 'Give it a home when you have a moment.',
    },
  },
};
// → catalog key home.dropZone.bodyOne, L10n.Home.DropZone.bodyOne
```

- Its groups join the `strings.ts` groups of the same path (`home.dropZone` above),
  so the copy sits next to the screen's other strings in `L10n`.
- Everything else must be new: the script **fails** on a key that already
  exists in `strings.ts` or in another native file, and on a file not named
  after an area.
- Strings, format strings and plurals or substitutions work as for
  `strings.ts`, and every entry goes into the parity fixture evaluated by the
  real TS. `PLANS` is not open to native files: instead of a boolean or zero
  branch, give each branch its own key and choose between them in Swift (the
  script says so when it meets one). The same goes for a count that changes the
  wording without being shown ("Give it a home" for one): a derived plural needs
  the count in its text, so `bodyOne` above is a key of its own beside
  `strings.ts`'s `home.dropZone.body`.
- Each native entry's doc ends with "Native only (native/<area>.ts)."
- Match the voice of `strings.ts`: short, plain, no jargon, sentence case,
  British spelling, typographic quotes and apostrophes (`’`, `“…”`).

Areas each edit only their own file and regenerate. When branches merge, the
generated outputs may conflict; resolve them by re-running the script.

It needs only Node and the `typescript` package from this folder's `package.json` (`npm ci`
here). It transpiles the TS files in memory (`ts.transpileModule`), runs them, and reads
parameter names, types and doc comments from the syntax tree.

## Outputs (all generated; do not edit)

| File | What |
|---|---|
| `Packages/InventoryKit/Sources/InventoryStrings/Resources/Localizable.xcstrings` | The catalog, English and each translation (the script prints the key count and the languages) |
| `Packages/InventoryKit/Sources/InventoryStrings/L10n.swift` | `public enum L10n`, one member per strings.ts and native entry, plus the internal `…Keys` entries the hand-written code composes |
| `Packages/InventoryKit/Tests/InventoryStringsTests/Fixtures/strings-parity.json` | Every strings.ts and native entry evaluated by the real TS over a spread of arguments, plus format.ts vectors |
| `Packages/InventoryKit/Tests/InventoryStringsTests/StringsParityDispatch.swift` | Maps each path to its Swift accessor for the parity test |
| `Packages/InventoryKit/Tests/InventoryStringsTests/Fixtures/strings-parity-nl.json` | Every accessor's Dutch wording over the same arguments, from running `locales/nl.ts` |

Hand-written, next to the generated code: `L10n+Logic.swift` (the 28 functions
that branch), `L10nRuntime.swift` (lookup), `Format.swift` (format.ts),
`JSText.swift` (JS `toLowerCase` and `charAt(0).toUpperCase()` semantics).

## Keys and accessors

- The catalog key is the dotted TS path: `boot.opening`, `errors.offline.title`,
  `onboarding.facts.0`. Lookup maps get one key per entry:
  `entities.typeNames.box`, `entities.colourNames.5B8DEF` (hex without `#`),
  `entities.iconNames.sofa` (a slug, because the TS key is an emoji),
  `suggestions.failedBody.rate_limited` (the wire code).
- Swift mirrors the tree: `L10n.Common.cancel`, `L10n.Errors.Offline.title`,
  `L10n.Tabs.waitingA11y(count:)`, `L10n.Rows.itemA11y(name:where:quantity:)`.
  Lookup maps also have a subscript that matches keys exactly, as JS does:
  `L10n.Entities.TypeNames["box"]`, `L10n.Entities.IconNames["🛋️"]`.
- `format.ago.*` keys back `Format.ago` (spec 08 §3.3) and `format.dateLocale` backs
  `Format.longDate`; they are not in strings.ts.

## How function-valued strings become catalog entries

The script calls each function with sentinel arguments and turns the result into
a format string (`%@` for text, `%lld` for counts; positional when there is more
than one argument). It then calls it again with each count set to 1. When the
wording changes beyond the number (`plural()`, `count === 1 ? … : …`), that count
becomes a plural variation (one count decides the sentence) or a substitution
(several arguments). Everything else stays a plain format.

Functions with other logic are listed in `PLANS` in `generate.mjs`: booleans
(`offline`, `hasLabel`, `on`, `expanded`), zero branches (`entities.contents`,
`search.summary`, `capture.doneA11y`, …) and the lower-cased type names. Each
branch gets its own key, for example `quantity.notSavedNamed.offline` and
`.other`, or `entities.unnamedContainer.box`; the branching is hand-written in
`L10n+Logic.swift`, the same as the TS. `rows.addedShort` has no key: it only
upper-cases the first letter of its argument.

Before writing anything, the script renders every derived entry the way
Foundation will and compares it with the TS output for every test argument,
and checks that each plan covers every argument set exactly once. A change in
strings.ts that the plans no longer describe stops the script with a message
that names the entry.

## Runtime: SwiftPM does not compile String Catalogs

Xcode compiles `Localizable.xcstrings` into `.strings` and `.stringsdict` files
in the app's `InventoryKit_InventoryStrings.bundle`. **The SwiftPM command line
(`swift test`, `scripts/mac.sh test`) only copies the `.xcstrings` file into the
bundle**, so every lookup there misses. To make both work:

- Every accessor calls `Bundle.module.localizedString(forKey:value:table:)` with
  the exact English as the fallback value. For plural entries the fallback is
  resolved in Swift first (`one` for exactly 1, like the TS), so under
  `swift test` the output is still exactly the strings.ts output.
- Arguments are formatted with `String(format:locale:arguments:)` and **no
  locale** (`nil`). This matters, because JS template literals neither group
  digits nor touch the text:
  - With any locale, `en_US_POSIX` included, Foundation wraps each `%@` argument
    in U+2068…U+2069 bidi isolates once right-to-left text is involved (a Hebrew
    or Arabic name, a bidi mark). On iOS the other arguments of that sentence are
    wrapped too: `In ⁨שלום⁩, label ⁨Garage⁩`.
  - Every locale except `en_US_POSIX` also groups digits (`1,234`, `1 234`).
  - With no locale, a compiled plural entry takes the plural rule of its own
    table's language (English here, so `one` is exactly 1), not the device's. A
    French phone still reads "0 items" and a Russian one "21 items"; with
    `locale: .current` they would read "0 item" and "21 item".
  - Measured with Xcode 26.3 on macOS 15.7 and the iOS 26 simulator.
- `String(localized:)` is not used. Its interpolated integers are always grouped
  by locale, and its arguments come from the default value, which cannot hold
  plural variants.

The tests in `StringsParityTests` cover every path:

- `every accessor reproduces strings.ts` runs each accessor as the app does
  (`Bundle.module` with the fallback), then again against a bundle without a
  catalog, so the English fallback is checked in every build.
- `the compiled catalog reproduces strings.ts through every accessor` (macOS
  only) compiles the catalog with Xcode's own `xcstringstool` into a temporary
  bundle and runs every accessor against it with the fallback turned off. It also
  checks that every catalog key is read by some accessor, and that every key an
  accessor reads exists. The app's `InventoryKit_InventoryStrings.bundle` holds
  the same `.strings` and `.stringsdict` content as this output.
- `the compiled catalog reproduces the Dutch copy through every accessor` (macOS only)
  runs the same accessors against the compiled `nl.lproj`, with the fallback off, and expects
  `strings-parity-nl.json`.
- `the module's compiled catalog reproduces strings.ts through every accessor`
  makes the same strict run against `Bundle.module` itself, when Xcode built it.
  `swift test` skips it. To run it on this checkout's iOS simulator, optionally
  under another device language:

  ```sh
  native-ios/scripts/mac.sh shell 'cd Packages/InventoryKit && xcodebuild test \
    -scheme InventoryKit-Package -destination "id=$udid" \
    -only-testing:InventoryStringsTests -testLanguage ru -testRegion RU'
  ```

  It passes under the simulator's default locale, `ru_RU` and `fr_FR`. It expects English, so
  it fails under `-testLanguage nl`, where the module answers in Dutch.

Xcode 26 also generates internal `LocalizedStringResource` symbols for the
catalog in the InventoryStrings target. They are unused and harmless.
