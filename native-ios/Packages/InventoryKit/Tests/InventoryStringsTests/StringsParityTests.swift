import Foundation
import Testing
@testable import InventoryStrings

/// Every strings.ts entry, static or function, against the output of the real
/// TypeScript (Fixtures/strings-parity.json).
@Suite("strings.ts parity")
struct StringsParityTests {
    static let fixture = StringsFixture.shared

    static func expectParity(_ entry: StringsFixture.Entry) throws {
        for testCase in entry.cases {
            let actual = try callStringsAccessor(entry.path, testCase.args)
            #expect(
                sameText(actual, testCase.expected),
                "\(entry.path)(\(testCase.args.map(\.description).joined(separator: ", "))) gave \(String(reflecting: actual)), strings.ts gives \(String(reflecting: testCase.expected))"
            )
        }
    }

    /// Runs every accessor (and `Format.ago`) against `bundle` with the English
    /// fallback switched off, and returns the catalog keys they read.
    static func expectStrictParity(_ bundle: Bundle) throws -> Set<String> {
        try expectStrictParity(bundle, entries: fixture.entries, ago: fixture.format.ago, dateLocale: fixture.format.dateLocale)
    }

    /// The same run against any language's expected wording.
    static func expectStrictParity(
        _ bundle: Bundle, entries: [StringsFixture.Entry], ago: [StringsFixture.Ago], dateLocale: String
    ) throws -> Set<String> {
        let log = L10nRuntime.KeyLog()
        try L10nRuntime.$override.withValue(.init(bundle: bundle, strict: true, log: log)) {
            for entry in entries {
                try expectParity(entry)
            }
            for vector in ago {
                #expect(sameText(Format.ago(vector.ms, now: vector.now), vector.expected), "ago(\(vector.ms), now: \(vector.now))")
            }
            #expect(Format.LocaleKeys.dateLocale == dateLocale)
        }
        return log.keys
    }

    /// Every catalog key is reachable from an accessor, and every key an accessor reads exists.
    static func expectKeyCoverage(_ resolved: Set<String>) {
        let expected = Set(fixture.catalogKeys)
        #expect(expected.subtracting(resolved).sorted() == [], "catalog keys no accessor reads")
        #expect(resolved.subtracting(expected).sorted() == [], "keys accessors read that the catalog lacks")
    }

    /// First the default path, as the app calls it: `Bundle.module` with the English
    /// fallback (under `swift test` the catalog is only copied, so this is the
    /// fallback; in an Xcode build it is the compiled catalog). Then the fallback on
    /// its own, against a bundle with no catalog, so it is checked in either build.
    @Test("every accessor reproduces strings.ts", arguments: StringsFixture.shared.entries.map(\.path))
    func accessorMatchesStringsTs(path: String) throws {
        let entry = try #require(Self.fixture.entries.first { $0.path == path })
        try Self.expectParity(entry)
        try #require(NoCatalog.holdsNoCatalog, "the test bundle must not hold a Localizable table")
        try L10nRuntime.$override.withValue(.init(bundle: NoCatalog.bundle, strict: false, log: nil)) {
            try Self.expectParity(entry)
        }
    }

    /// The app's own lookup with the fallback switched off: `Bundle.module` as Xcode
    /// builds it, in the app or in the package tests run by xcodebuild on a simulator
    /// (see scripts/strings/README.md). `swift test` only copies the catalog, so it
    /// skips this; the xcstringstool test below covers the same files there.
    @Test(
        "the module's compiled catalog reproduces strings.ts through every accessor",
        .enabled(if: L10nRuntime.bundle.url(forResource: "Localizable", withExtension: "strings") != nil,
                 "Bundle.module holds a compiled catalog only in Xcode builds")
    )
    func moduleCatalogMatchesStringsTs() throws {
        Self.expectKeyCoverage(try Self.expectStrictParity(L10nRuntime.bundle))
    }

    #if os(macOS)
    /// The app path: the catalog compiled by xcstringstool (the same files Xcode puts
    /// in the app), resolved through Foundation, with no English fallback.
    @Test("the compiled catalog reproduces strings.ts through every accessor")
    func compiledCatalogMatchesStringsTs() throws {
        let compiled = try CompiledCatalog.result.get()
        Self.expectKeyCoverage(try Self.expectStrictParity(compiled.bundle))
    }

    @Test("xcstringstool compiles the catalog without warnings")
    func catalogCompilesCleanly() throws {
        let compiled = try CompiledCatalog.result.get()
        #expect(compiled.log.trimmingCharacters(in: .whitespacesAndNewlines) == "")
    }

    @Test("the compiled catalog holds every key and no extras")
    func compiledCatalogKeys() throws {
        let compiled = try CompiledCatalog.result.get()
        let folder = compiled.directory.appendingPathComponent("en.lproj")
        let strings = NSDictionary(contentsOf: folder.appendingPathComponent("Localizable.strings")) as? [String: Any] ?? [:]
        let plurals = NSDictionary(contentsOf: folder.appendingPathComponent("Localizable.stringsdict")) as? [String: Any] ?? [:]
        let keys = Set(strings.keys).union(plurals.keys)
        #expect(keys == Set(Self.fixture.catalogKeys))
    }

    /// The Dutch half of the same files: every accessor, with its English arguments,
    /// against what locales/nl.ts says for them. An `.lproj` folder is a bundle of its own.
    @Test("the compiled catalog reproduces the Dutch copy through every accessor")
    func compiledCatalogMatchesDutch() throws {
        let compiled = try CompiledCatalog.result.get()
        let bundle = try #require(Bundle(url: compiled.directory.appendingPathComponent("nl.lproj")))
        let dutch = LocaleFixture.dutch
        #expect(dutch.entries.map(\.path) == Self.fixture.entries.map(\.path))
        Self.expectKeyCoverage(
            try Self.expectStrictParity(bundle, entries: dutch.entries, ago: dutch.ago, dateLocale: dutch.dateLocale)
        )
    }

    @Test("the compiled Dutch catalog holds every key, and dates follow it")
    func compiledDutchKeysAndDates() throws {
        let compiled = try CompiledCatalog.result.get()
        let folder = compiled.directory.appendingPathComponent("nl.lproj")
        let strings = NSDictionary(contentsOf: folder.appendingPathComponent("Localizable.strings")) as? [String: Any] ?? [:]
        let plurals = NSDictionary(contentsOf: folder.appendingPathComponent("Localizable.stringsdict")) as? [String: Any] ?? [:]
        #expect(Set(strings.keys).union(plurals.keys) == Set(Self.fixture.catalogKeys))
        let bundle = try #require(Bundle(url: folder))
        L10nRuntime.$override.withValue(.init(bundle: bundle, strict: true, log: nil)) {
            #expect(Format.longDate(1_788_350_400_000, timeZone: .gmt) == "2 september 2026")
            #expect(L10n.Item.stampAdded(date: Format.longDate(1_788_350_400_000, timeZone: .gmt)) == "Toegevoegd op 2 september 2026.")
            #expect(L10n.Home.summary(spaces: 1, containers: 1234, items: 0) == "1 locatie, 1234 opbergplekken en 0 items.")
            #expect(L10n.Entities.unnamedContainer(typeName: L10n.Entities.TypeNames.crate) == "Een krat zonder naam")
            #expect(L10n.Rows.addedShort(ago: Format.ago(0, now: 0)) == "Zojuist")
        }
    }

    /// Build 19's copy fixes, in both languages: the inventory's first section is Overview in
    /// English and stays Start in Dutch, the drop-zone card says "it" of one item, and the import
    /// offer's navigation title is short enough for an iPhone SE.
    @Test("the copy fixes: Overview (Start in Dutch), “it” for one waiting item, the import offer's short title")
    func copyFixes() throws {
        #expect(L10n.Inventory.Sections.overview == "Overview")
        #expect(L10n.Home.DropZone.bodyOne == "Give it a home when you have a moment.")
        #expect(L10n.Home.DropZone.body == "Give them a home when you have a moment.")
        #expect(L10n.Inventory.ImportOffer.screenTitle == "This phone’s inventory")
        let compiled = try CompiledCatalog.result.get()
        let bundle = try #require(Bundle(url: compiled.directory.appendingPathComponent("nl.lproj")))
        L10nRuntime.$override.withValue(.init(bundle: bundle, strict: true, log: nil)) {
            #expect(L10n.Inventory.Sections.overview == "Start")
            #expect(L10n.Home.DropZone.bodyOne == "Geef het een plek als je even tijd hebt.")
            #expect(L10n.Home.DropZone.body == "Geef ze een plek als je even tijd hebt.")
            #expect(L10n.Inventory.ImportOffer.screenTitle == "Voorraad van deze telefoon")
        }
    }

    /// Spec 08 §11 (a).
    @Test("every compiled key resolves to a non-empty value that is not its key")
    func compiledValuesAreReal() throws {
        let compiled = try CompiledCatalog.result.get()
        for key in Self.fixture.catalogKeys {
            let value = compiled.bundle.localizedString(forKey: key, value: "\u{0}missing", table: nil)
            #expect(value != "\u{0}missing" && !value.isEmpty && value != key, "\(key)")
        }
    }
    #endif

    @Test("the source catalog holds every key and no extras")
    func sourceCatalogKeys() throws {
        let data = try Data(contentsOf: CatalogSource.url)
        let json = try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(json["sourceLanguage"] as? String == "en")
        #expect(Self.fixture.languages == ["en", "nl"])
        let strings = try #require(json["strings"] as? [String: [String: Any]])
        #expect(Set(strings.keys) == Set(Self.fixture.catalogKeys))
        for (key, entry) in strings {
            let localizations = entry["localizations"] as? [String: Any]
            for language in Self.fixture.languages {
                #expect(localizations?[language] != nil, "\(key) has a value in \(language)")
            }
            #expect(localizations?.count == Self.fixture.languages.count, "\(key) has no other language")
            #expect(entry["extractionState"] as? String == "manual", "\(key) is managed by the generator")
        }
    }

    @Test("every strings.ts path has a parity entry")
    func fixtureCoversEveryAccessor() throws {
        // The dispatch is generated from the same tree; an unknown path would throw here.
        for entry in Self.fixture.entries {
            #expect(!entry.cases.isEmpty, "\(entry.path)")
            _ = try callStringsAccessor(entry.path, entry.cases[0].args)
        }
        #expect(Self.fixture.entries.count == Set(Self.fixture.entries.map(\.path)).count)
    }
}

/// Spec 08 §11 (c), (d) and the lookup-map semantics.
@Suite("L10n")
struct L10nTests {
    @Test("emoji keys keep their exact code points")
    func emojiKeysRoundTrip() {
        let sofa = L10n.Entities.IconNames.allKeys[0]
        #expect(sofa.unicodeScalars.map(\.value) == [0x1F6CB, 0xFE0F])
        #expect(L10n.Entities.IconNames["\u{1F6CB}\u{FE0F}"] == "Sofa")
        #expect(L10n.Entities.IconNames["\u{1F6CB}"] == nil)
        #expect(L10n.Entities.IconNames[" \u{1F697}"] == nil)
    }

    @Test("where.notFiledYet keeps its two no-break spaces")
    func notFiledYetKeepsNoBreakSpaces() {
        #expect(L10n.Where.notFiledYet.unicodeScalars.filter { $0 == "\u{00A0}" }.count == 2)
        #expect(L10n.Where.notFiledYet == "\u{00A0}·\u{00A0}not filed yet")
    }

    @Test("lookup maps match keys exactly, as JS objects do")
    func mapsAreExact() {
        #expect(L10n.Entities.TypeNames["box"] == "Box")
        #expect(L10n.Entities.TypeNames["Box"] == nil)
        #expect(L10n.Entities.ColourNames["#5B8DEF"] == "Blue")
        #expect(L10n.Entities.ColourNames["#5b8def"] == nil)
        #expect(L10n.Suggestions.FailedBody["rate_limited"] == L10n.Suggestions.FailedBody.rate_limited)
        // é precomposed and decomposed are equal to Swift's ==, not to JS ===.
        #expect(L10nRuntime.same("\u{00E9}", "e\u{0301}") == false)
    }

    /// Foundation wraps right-to-left arguments in U+2068…U+2069 when it formats
    /// with a locale (on iOS, the other arguments too); JS template literals never do.
    @Test("right-to-left names come through without bidi isolates")
    func rightToLeftNamesAreNotIsolated() {
        #expect(sameText(L10n.A11y.inSpace(space: "שלום", spelled: "B O X"), "In שלום, label B O X"))
        #expect(sameText(L10n.Container.sub(type: "مرحبا", items: 2), "مرحبا · 2 items"))
        #expect(sameText(L10n.Qr.shareMessage(label: "מחסן", code: "BOX-7K2M"), "מחסן (BOX-7K2M)"))
        #expect(sameText(L10n.Search.total(name: "סוללות", count: 14, places: 2), "“סוללות”: ×14 in 2 places"))
    }

    @Test("counts are never grouped, whatever the locale")
    func countsAreNotGrouped() {
        #expect(L10n.Rows.times(count: 1234) == "×1234")
        #expect(L10n.Entities.items(count: 1_000_000) == "1000000 items")
        #expect(L10n.Home.summary(spaces: 1, containers: 1234, items: 0) == "1 space, 1234 containers and 0 items.")
    }
}
