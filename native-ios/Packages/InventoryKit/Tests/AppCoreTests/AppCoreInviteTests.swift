@testable import AppCore
import Foundation
import Testing
import ThuisAPI

/// Account > Invite someone, against answers recorded from a server (Fixtures/README.md).
@MainActor
@Suite struct AppCoreInviteTests {
    private func make(_ more: [String: [AppCoreAnswer]] = [:]) throws -> (InviteModel, AppCoreScriptedTransport) {
        var answers: [String: [AppCoreAnswer]] = [
            "authz_presets_list": [.ok(try AppCoreFixtures.text("authz_presets_list.admin"))],
            "authz_spaces_list": [.ok(try AppCoreFixtures.text("authz_spaces_list.admin_shared"))],
            "authz_people_list": [.ok(try AppCoreFixtures.text("authz_people_list.admin"))],
            "identity_invites_create": [.json(.created, try AppCoreFixtures.text("identity_invites_create.new_person"))],
        ]
        answers.merge(more) { $1 }
        let transport = AppCoreScriptedTransport(answers)
        return (InviteModel(client: AppCoreFixtures.client(transport), language: "nl"), transport)
    }

    private func body(_ transport: AppCoreScriptedTransport, at index: Int = 0) throws -> Components.Schemas.CreateInvite {
        let sent = transport.sentBodies("identity_invites_create")
        return try ThuisJSON.decoder.decode(Components.Schemas.CreateInvite.self, from: try #require(sent.indices.contains(index) ? sent[index] : nil))
    }

    @Test("a name is all it takes: Partner, and editor in the household's space")
    func defaults() async throws {
        let (model, transport) = try make()
        #expect(!model.canCreate)
        await model.load()
        #expect(!model.loadFailed)
        #expect(!model.canCreate)
        model.name = "  Robin "
        #expect(model.canCreate)
        let partner = try #require(model.presets.first { $0.name == "Partner" })
        #expect(model.presetID == partner.id)
        #expect(model.spaces.map(\.role) == [.editor, nil])

        await model.inviteNewPerson()
        let sent = try body(transport)
        #expect(sent.displayName == "Robin")
        #expect(sent.locale == "nl")
        #expect(sent.presetId == partner.id)
        #expect(sent.userId == nil)
        #expect(sent.spaces?.map(\.spaceId) == [model.spaces[0].id])
        #expect(sent.spaces?.map(\.role) == [.editor])
        let invitation = try #require(model.invitation)
        #expect(invitation.name == "Robin")
        #expect(invitation.isNewPerson)
        #expect(invitation.url.contains("/invite/thuis_i_"))
        #expect(invitation.state == .open)
    }

    @Test("what the admin chose is what is sent, and survives a reload")
    func choices() async throws {
        let (model, transport) = try make()
        await model.load()
        model.name = "Kim"
        model.presetID = nil
        model.spaces[0].role = nil
        model.spaces[1].role = .viewer
        await model.load()
        #expect(model.spaces.map(\.role) == [nil, .viewer])
        await model.inviteNewPerson()
        let sent = try body(transport)
        #expect(sent.presetId == nil)
        #expect(sent.spaces?.map(\.spaceId) == [model.spaces[1].id])
        #expect(sent.spaces?.map(\.role) == [.viewer])
    }

    @Test("someone who is in gets a code by tapping their name; people switched off are not offered")
    func newPhone() async throws {
        let (model, transport) = try make(["identity_invites_create": [.json(.created, try AppCoreFixtures.text("identity_invites_create.existing_person"))]])
        await model.load()
        #expect(model.people.contains { $0.status == .active })
        #expect(!model.people.contains { $0.status == .disabled })
        let person = try #require(model.people.first { $0.status == .active })
        await model.newPhone(for: person)
        let sent = try body(transport)
        #expect(sent.userId == person.id)
        #expect(sent.displayName == nil)
        #expect(model.invitation?.isNewPerson == false)
        #expect(model.invitation?.name == person.displayName)
    }

    @Test("the code follows its invite until the person is in; a failed request is asked again")
    func joins() async throws {
        let (model, transport) = try make(["identity_invites_get": [
            .ok(try AppCoreFixtures.text("identity_invites_get.open")),
            .failure,
            .ok(try AppCoreFixtures.text("identity_invites_get.used")),
        ]])
        await model.load()
        model.name = "Robin"
        await model.inviteNewPerson()
        await model.watch(every: .milliseconds(1))
        #expect(model.invitation?.state == .joined)
        #expect(transport.sent("identity_invites_get").count == 3)
        model.finish()
        #expect(model.invitation == nil)
        #expect(model.name.isEmpty)
    }

    @Test("a code that ended is replaced for the same person, who stays new")
    func renews() async throws {
        let (model, transport) = try make(["identity_invites_get": [.ok(try AppCoreFixtures.text("identity_invites_get.revoked"))]])
        await model.load()
        model.name = "Robin"
        await model.inviteNewPerson()
        let first = try #require(model.invitation)
        await model.watch(every: .milliseconds(1))
        #expect(model.invitation?.state == .ended)
        await model.renew()
        let sent = try body(transport, at: 1)
        #expect(sent.userId == first.userID)
        #expect(sent.displayName == nil)
        #expect(model.invitation?.state == .open)
        #expect(model.invitation?.isNewPerson == true)
        #expect(model.invitation?.name == "Robin")
    }

    @Test("a refusal keeps the form with its reason; no server says so too")
    func failures() async throws {
        let (model, transport) = try make(["identity_invites_create": [
            .problem(.forbidden, AppCoreFixtures.problem(status: 403, code: "forbidden")),
            .failure,
        ]])
        await model.load()
        model.name = "Robin"
        await model.inviteNewPerson()
        #expect(model.problem?.code == .forbidden)
        #expect(model.createFailed)
        await model.inviteNewPerson()
        #expect(model.problem == nil)
        #expect(model.createFailed)
        #expect(model.invitation == nil)
        #expect(model.name == "Robin")

        transport.answer("authz_people_list", with: [.failure])
        await model.load()
        #expect(model.loadFailed)
        #expect(model.canCreate)
    }
}

@Suite struct AppCoreBrowserSignInTests {
    @Test("the phone names the browser first and signs it in only when asked to")
    func approves() async throws {
        let transport = AppCoreScriptedTransport([
            "identity_browser_sign_in_look": [.ok(#"{"browser":"Chrome on Mac","expires_at":"2027-03-14T10:00:00Z"}"#)],
            "identity_browser_sign_in_approve": [.empty(.noContent)],
        ])
        let client = AppCoreFixtures.client(transport)
        let asking = try await BrowserSignIn.look(code: "c0de", client: client)
        #expect(asking == BrowserSignIn(code: "c0de", browser: "Chrome on Mac"))
        #expect(transport.sent("identity_browser_sign_in_approve").isEmpty)
        try await asking.approve(client: client)
        #expect(transport.sentBodies("identity_browser_sign_in_approve").map { String(decoding: $0, as: UTF8.self) }.first?.contains("c0de") == true)
    }

    @Test("a code that is gone says to reload the page")
    func gone() async throws {
        let transport = AppCoreScriptedTransport(["identity_browser_sign_in_look": [
            .problem(.notFound, AppCoreFixtures.problem(status: 404, code: "not_found", reason: "identity.browser_sign_in_gone")),
        ]])
        do {
            _ = try await BrowserSignIn.look(code: "old", client: AppCoreFixtures.client(transport))
            Issue.record("expected a problem")
        } catch let problem as ThuisProblem {
            #expect(ProblemTexts.thuis(language: "en").text(for: problem) == "This QR code no longer works. Reload the page on your computer and scan the new one.")
        }
    }
}
