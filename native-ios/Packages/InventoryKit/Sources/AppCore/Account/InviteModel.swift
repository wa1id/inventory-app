import Foundation
import Observation
import ThuisAPI

/// Account > Invite someone (docs/thuis/sign-in.md, "Inviting"): the form for someone new, a new
/// code for someone who is in already, and the QR code on screen until its person is in. Admin
/// only (`/me.user.is_admin`).
@MainActor
@Observable
public final class InviteModel {
    public typealias Person = Components.Schemas.PagePerson.ItemsPayloadPayload
    public typealias Role = Components.Schemas.SpaceRole

    /// A shared space on the form. `role` nil: they do not join it.
    public struct SpaceChoice: Sendable, Hashable, Identifiable {
        public let id: String
        public let name: String
        public var role: Role?
    }

    public struct Preset: Sendable, Hashable, Identifiable {
        public let id: String
        public let name: String
    }

    /// An invite on screen.
    public struct Invitation: Sendable, Hashable, Identifiable {
        public enum State: Sendable, Hashable {
            case open
            /// They are in.
            case joined
            /// Expired, or replaced by a newer one.
            case ended
        }

        public let id: String
        public let userID: String
        public let name: String
        /// What the QR code holds. A secret: shown, never logged or stored.
        public let url: String
        public let expiresAt: Date
        /// Someone new, or another phone for someone who is in already.
        public let isNewPerson: Bool
        public var state: State = .open
    }

    // The form.
    public var name = ""
    public var presetID: String?
    public var spaces: [SpaceChoice] = []

    public private(set) var presets: [Preset] = []
    /// Who can get a code for another phone, by name: everyone not switched off.
    public private(set) var people: [Person] = []
    public private(set) var isLoading = false
    public private(set) var loadFailed = false
    public private(set) var isCreating = false
    /// The last code could not be made. Nil with `createFailed` when the server was not reached.
    public private(set) var problem: ThuisProblem?
    public private(set) var createFailed = false
    /// The QR code on screen, nil on the form.
    public private(set) var invitation: Invitation?

    @ObservationIgnored private let client: Client
    @ObservationIgnored private let language: String
    @ObservationIgnored private var loaded = false

    /// The preset a new person gets unless the admin picks another (the server's own name for it).
    static let defaultPreset = "Partner"

    public init(client: Client, language: String) {
        self.client = client
        self.language = language
    }

    public var trimmedName: String {
        name.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public var canCreate: Bool {
        loaded && !isCreating && !trimmedName.isEmpty && trimmedName.count <= 80
    }

    /// The presets, shared spaces and people. What the admin already chose stays.
    public func load() async {
        guard !isLoading else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            async let presetRows = client.authzPresetsList().value { try $0.ok.body.json }
            async let spaceRows = client.authzSpacesList(query: .init(scope: .shared, limit: 200)).value { try $0.ok.body.json }
            async let personRows = client.authzPeopleList(query: .init(limit: 200)).value { try $0.ok.body.json }
            let (newPresets, newSpaces, newPeople) = try await (presetRows, spaceRows, personRows)
            presets = newPresets.map { Preset(id: $0.id, name: $0.name) }
            people = newPeople.items
                .filter { $0.status != .disabled }
                .sorted { $0.displayName.localizedStandardCompare($1.displayName) == .orderedAscending }
            let shared = newSpaces.items.filter { $0.kind == .shared }.map { (id: $0.id, name: $0.name) }
            if loaded {
                let chosen = Dictionary(uniqueKeysWithValues: spaces.map { ($0.id, $0.role) })
                spaces = shared.map { SpaceChoice(id: $0.id, name: $0.name, role: chosen[$0.id] ?? nil) }
                if !presets.contains(where: { $0.id == presetID }) { presetID = nil }
            } else {
                // The household's space is the first one made; ids are in that order. Any other
                // shared space is the admin's to add.
                spaces = shared.enumerated().map { index, space in
                    SpaceChoice(id: space.id, name: space.name, role: index == 0 ? .editor : nil)
                }
                presetID = presets.first { $0.name == Self.defaultPreset }?.id
            }
            loaded = true
            loadFailed = false
        } catch {
            loadFailed = true
        }
    }

    /// Makes the invite of the form.
    public func inviteNewPerson() async {
        guard canCreate else { return }
        let body = Components.Schemas.CreateInvite(
            displayName: trimmedName,
            locale: language,
            presetId: presetID,
            spaces: spaces.compactMap { space in space.role.map { .init(role: $0, spaceId: space.id) } }
        )
        await create(body, name: trimmedName)
    }

    /// Makes a code that signs `person` in on another phone. Their other phones stay signed in.
    public func newPhone(for person: Person) async {
        await create(.init(userId: person.id), name: person.displayName)
    }

    /// A new code for the person whose code ended. It never makes a second person: the first
    /// invite made them already.
    public func renew() async {
        guard let invitation else { return }
        await create(.init(userId: invitation.userID), name: invitation.name)
    }

    private func create(_ body: Components.Schemas.CreateInvite, name: String) async {
        guard !isCreating else { return }
        isCreating = true
        defer { isCreating = false }
        problem = nil
        createFailed = false
        do {
            let made = try await client.identityInvitesCreate(body: .json(body)).value { try $0.created.body.json }
            invitation = Invitation(
                id: made.id,
                userID: made.userId,
                name: name,
                url: made.url,
                expiresAt: made.expiresAt,
                isNewPerson: made.newPerson || (invitation?.userID == made.userId && invitation?.isNewPerson == true)
            )
        } catch let problem as ThuisProblem {
            self.problem = problem
            createFailed = true
        } catch {
            createFailed = true
        }
    }

    /// Follows the invite on screen until its person is in or it ends. The view runs it for as
    /// long as the code shows; a request that fails is simply asked again.
    public func watch(every pause: Duration = .seconds(2), clock: any Clock<Duration> = ContinuousClock()) async {
        while let current = invitation, current.state == .open, !Task.isCancelled {
            do { try await clock.sleep(for: pause) } catch { return }
            guard let status = try? await client.identityInvitesGet(path: .init(id: current.id)).value({ try $0.ok.body.json }),
                  invitation?.id == current.id else { continue }
            switch status.state {
            case .open: break
            case .used: invitation?.state = .joined
            case .revoked, .expired: invitation?.state = .ended
            }
        }
    }

    /// Back to an empty form (Done). An open code keeps working until it expires.
    public func finish() {
        invitation = nil
        name = ""
        problem = nil
        createFailed = false
    }
}
