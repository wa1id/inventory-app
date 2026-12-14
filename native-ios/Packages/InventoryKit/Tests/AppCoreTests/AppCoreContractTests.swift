import AppCore
import Foundation
import Testing
import ThuisAPI

private func appCoreMe(admin: Bool = false, permissions: [String] = ["inventory.read", "inventory.write"]) throws -> Components.Schemas.Me {
    let permissionsJSON = String(decoding: try JSONEncoder().encode(permissions), as: UTF8.self)
    let json = """
    {"user":{"id":"u1","display_name":"Sam","is_admin":\(admin),"locale":"en"},
     "session":{"id":"s1","kind":"app"},
     "spaces":[{"id":"personal","kind":"personal","name":"Sam","role":"owner"},
               {"id":"home","kind":"shared","name":"Home","role":"editor"},
               {"id":"cabin","kind":"shared","name":"Cabin","role":"viewer"}],
     "permissions":\(permissionsJSON),
     "modules":[], "scopes":["mine","shared"\(admin ? ",\"all\"" : "")]}
    """
    return try JSONDecoder().decode(Components.Schemas.Me.self, from: Data(json.utf8))
}

@Suite struct AppCoreSpaceSelectionTests {
    @Test func listScopesNeverSayMine() {
        #expect(SpaceSelection.mySpaces.listScope == nil)
        #expect(SpaceSelection.space(id: "home").listScope == nil)
        #expect(SpaceSelection.space(id: "home").spaceID == "home")
        #expect(SpaceSelection.all.listScope == .all)
    }

    @Test func syncScopeIsAllOnlyForAll() {
        #expect(SpaceSelection.mySpaces.inventorySyncScope == nil)
        #expect(SpaceSelection.space(id: "home").inventorySyncScope == nil)
        #expect(SpaceSelection.all.inventorySyncScope == .all)
    }

    @Test func showsFiltersByMembership() {
        let mine: Set = ["personal", "home"]
        #expect(SpaceSelection.mySpaces.shows(spaceID: "home", memberOf: mine))
        #expect(!SpaceSelection.mySpaces.shows(spaceID: "alex-personal", memberOf: mine))
        #expect(SpaceSelection.all.shows(spaceID: "alex-personal", memberOf: mine))
        #expect(!SpaceSelection.space(id: "home").shows(spaceID: "personal", memberOf: mine))
    }
}

@Suite struct AppCoreRightsTests {
    @Test func viewersAndMissingPermissionsCannotWrite() throws {
        let me = try appCoreMe()
        #expect(me.mayWrite("inventory.write", in: "home"))
        #expect(!me.mayWrite("inventory.write", in: "cabin"))
        #expect(!me.mayWrite("returns.write", in: "home"))
        #expect(me.writableSpaces(for: "inventory.write").map(\.id) == ["personal", "home"])
        #expect(me.personalSpace?.id == "personal")
    }

    @Test func theAdminMayWriteEverywhere() throws {
        let me = try appCoreMe(admin: true, permissions: [])
        #expect(me.mayWrite("returns.write", in: "cabin"))
        #expect(me.mayWrite("inventory.write", in: "someone-elses"))
    }

    @Test func newThingsGoToTheChosenSpaceElseTheRememberedElseAsk() throws {
        let me = try appCoreMe()
        #expect(NewThingSpace.resolve(permission: "inventory.write", me: me, selection: .space(id: "home"), remembered: nil) == .space(id: "home"))
        // A viewer's space is never the target, even when chosen.
        #expect(NewThingSpace.resolve(permission: "inventory.write", me: me, selection: .space(id: "cabin"), remembered: "home") == .space(id: "home"))
        #expect(NewThingSpace.resolve(permission: "inventory.write", me: me, selection: .mySpaces, remembered: nil) == .ask(["personal", "home"]))
        #expect(NewThingSpace.resolve(permission: "inventory.write", me: me, selection: .mySpaces, remembered: "cabin") == .ask(["personal", "home"]))
        #expect(NewThingSpace.resolve(permission: "returns.write", me: me, selection: .mySpaces, remembered: nil) == .none)
    }
}

@Suite struct AppCoreSessionOriginTests {
    let production = ThuisConfig(deviceName: "Test", language: "en")

    @Test func aSessionOnlyBelongsToItsServer() throws {
        let local = try #require(URL(string: "http://localhost:18180"))
        let session = ThuisSession(token: "t", sessionID: "s", userID: "u", expiresAt: nil, origin: local)
        #expect(!session.belongs(to: production))
        #expect(session.belongs(to: ThuisConfig(origin: local, deviceName: "Test", language: "en")))
        let prod = ThuisSession(token: "t", sessionID: "s", userID: "u", expiresAt: nil, origin: try #require(URL(string: "https://thuis.wystudio.be:443/")))
        #expect(prod.belongs(to: production))
    }

    @Test func developmentOriginsAreLoopbackOrLocal() throws {
        #expect(ThuisConfig.isDevelopmentOrigin(try #require(URL(string: "http://localhost:18180"))))
        #expect(ThuisConfig.isDevelopmentOrigin(try #require(URL(string: "http://127.0.0.1:18180"))))
        #expect(ThuisConfig.isDevelopmentOrigin(try #require(URL(string: "http://build-mac.local:18180"))))
        #expect(!ThuisConfig.isDevelopmentOrigin(ThuisConfig.productionOrigin))
        #expect(!ThuisConfig.isDevelopmentOrigin(try #require(URL(string: "http://localhost.evil.example"))))
    }

    @Test func platformIsIOSOrIPadOS() {
        #expect(ThuisConfig(deviceName: "x", language: "en", platform: "ipados").platform == "ipados")
        #expect(ThuisConfig(deviceName: "x", language: "en", platform: "visionos").platform == "ios")
    }
}

private struct AppCoreReturnsTexts: ProblemTextProvider {
    let reasons: Set<String> = ["returns.closed"]
    func text(for problem: ThuisProblem) -> String? { "Deze retour is afgesloten." }
}

@Suite struct AppCoreProblemTextTests {
    func problem(reason: String?, detail: String = "This label was printed 3 minutes ago.") -> ThuisProblem {
        ThuisProblem(status: 409, code: .conflict, reason: reason, detail: detail)
    }

    @Test func aKnownReasonUsesTheAreasText() {
        let texts = ProblemTexts(language: "en") { _ in "code text" }
        texts.register(AppCoreReturnsTexts())
        #expect(texts.text(for: problem(reason: "returns.closed")) == "Deze retour is afgesloten.")
        #expect(texts.claimedReasons == ["returns.closed"])
    }

    @Test func anUnknownReasonShowsTheEnglishDetailInEnglishOnly() {
        let english = ProblemTexts(language: "en") { _ in "code text" }
        let dutch = ProblemTexts(language: "nl") { _ in "codetekst" }
        #expect(english.text(for: problem(reason: "returns.newer")) == "This label was printed 3 minutes ago.")
        #expect(dutch.text(for: problem(reason: "returns.newer")) == "codetekst")
        #expect(english.text(for: problem(reason: "returns.newer", detail: " ")) == "code text")
    }

    @Test func noReasonUsesTheCodesText() {
        let english = ProblemTexts(language: "en") { _ in "code text" }
        #expect(english.text(for: problem(reason: nil)) == "code text")
    }
}

@Suite struct AppCoreRequestHelperTests {
    @Test func fileNamesArePercentEncoded() {
        #expect(FileNameHeader.value(for: "Retour Zalando é.pdf") == "Retour%20Zalando%20%C3%A9.pdf")
        #expect(FileNameHeader.value(for: "/private/var/Inbox/label.pdf") == "label.pdf")
    }

    @Test func onlyChangedFieldsAreSent() {
        #expect(FieldChange(original: "2026-12-20", edited: "2026-12-20") == .unchanged)
        #expect(FieldChange(original: "2026-12-20", edited: "2026-12-22") == .set("2026-12-22"))
        #expect(FieldChange<String>(original: "2026-12-20", edited: nil) == .cleared)
        #expect(FieldChange<String>(original: nil, edited: nil) == .unchanged)
        #expect(FieldChange<String>(original: nil, edited: "x").value == "x")
    }

    @Test func notificationDataIsReadable() {
        let ref = ThuisNotificationRef(id: "n1", kind: "printing.job_printed", data: Data(#"{"job_id":"j1","space_id":"sp"}"#.utf8))
        #expect(ref.string("job_id") == "j1")
        #expect(ref.string("case_id") == nil)
    }
}
