import AppCore
import Foundation
import Observation
import ThuisAPI

/// What the label editor needs from its host (the app's composition, or the share extension):
/// the client, the problem texts, the signed-in person, where the chosen space is remembered,
/// and the page pictures kept while the flow runs.
@MainActor
public struct LabelEditorContext {
    public let api: LabelEditorAPI
    public let texts: ProblemTexts
    public let account: any ThuisAccount
    public let spaces: LabelSpaceMemory
    public let previews: LabelPagePreviews

    public init(client: Client, problemTexts: ProblemTexts, account: any ThuisAccount, defaults: UserDefaults = .standard) {
        api = LabelEditorAPI(client: client)
        texts = problemTexts
        self.account = account
        spaces = LabelSpaceMemory(defaults: defaults)
        previews = LabelPagePreviews()
        // Idempotent: returns' feature registers the provider in the app too.
        LabelEditorProblems.register(in: problemTexts)
    }

    /// In the app: from what core gives every area.
    public init(dependencies: ThuisDependencies, defaults: UserDefaults = .standard) {
        self.init(client: dependencies.client, problemTexts: dependencies.problemTexts, account: dependencies.account, defaults: defaults)
    }
}

/// The space a person last chose for a new return (core.md, "Where new things go": remembered
/// per person). Returns' "Without a label" reads the same key, so both ask at most once.
public struct LabelSpaceMemory {
    let defaults: UserDefaults

    public init(defaults: UserDefaults) {
        self.defaults = defaults
    }

    /// The key, per person.
    public static func key(userID: String) -> String { "thuis.returns.newCaseSpace.\(userID)" }

    public func remembered(userID: String) -> String? {
        defaults.string(forKey: Self.key(userID: userID))
    }

    public func remember(_ spaceID: String, userID: String) {
        defaults.set(spaceID, forKey: Self.key(userID: userID))
    }
}

/// The signed-in person for a host without core's account model (the share extension): `/me`
/// as read once, "My spaces", refreshed after a 403.
@MainActor
@Observable
public final class LabelImportAccount: ThuisAccount {
    public let userID: String
    public private(set) var me: Components.Schemas.Me?
    public let selection: SpaceSelection = .mySpaces
    public private(set) var isOnline = true
    @ObservationIgnored let client: Client

    public init(me: Components.Schemas.Me, client: Client) {
        userID = me.user.id
        self.me = me
        self.client = client
    }

    public func refreshMe() async {
        do {
            me = try await client.meGet().value { try $0.ok.body.json }
            isOnline = true
        } catch is ThuisProblem {
            isOnline = true
        } catch {
            isOnline = false
        }
    }
}

/// "Open in Thuis" copies (label-editor.md, "Inbox"): the system puts them in `Documents/Inbox`;
/// the flow deletes one once its upload succeeded or the person left. Nothing outside that
/// folder is ever deleted.
public struct LabelInbox: Sendable {
    let documents: URL?

    public init(documents: URL? = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first) {
        self.documents = documents
    }

    /// Whether `file` is such a copy.
    public func holds(_ file: URL) -> Bool {
        guard let documents, file.isFileURL else { return false }
        let inbox = documents.appending(path: "Inbox", directoryHint: .isDirectory).standardizedFileURL.path
        return file.standardizedFileURL.path.hasPrefix(inbox + "/")
    }

    /// Deletes `file` when it is an Inbox copy; anything else stays.
    public func delete(_ file: URL) {
        guard holds(file) else { return }
        try? FileManager.default.removeItem(at: file)
    }
}
