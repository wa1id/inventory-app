import AppCore
import Foundation
import LabelEditor
import Observation
import ThuisAPI
import UIKit
import UniformTypeIdentifiers

/// What the share extension does before the import flow (label-editor.md, "Share extension"):
/// reads the one shared PDF or picture, reads the session the app stored in the shared Keychain
/// group (never writing it), checks that it belongs to this build's server, and asks `/me` for
/// the spaces and rights. It holds no cache.
@MainActor
@Observable
final class ShareModel {
    enum State: Equatable {
        case loading
        /// No session, or one of another server: "Open Thuis to sign in."
        case signIn
        /// The server ended the session (401): "Open Thuis to sign in again."
        case signInAgain
        /// Not exactly one PDF or picture.
        case oneFile
        /// `/me` did not answer: offline.
        case offline
        case importing
    }

    private(set) var state: State = .loading
    private(set) var flow: LabelImportFlowModel?
    @ObservationIgnored private let attachments: [NSItemProvider]
    @ObservationIgnored private let store: any SessionStore
    @ObservationIgnored private var file: (data: Data, name: String)?

    init(attachments: [NSItemProvider], store: any SessionStore = KeychainSessionStore.extensionReader()) {
        self.attachments = attachments
        self.store = store
    }

    /// The app's language, as the app chooses it.
    static var language: String { Bundle.main.preferredLocalizations.first == "nl" ? "nl" : "en" }

    func start() async {
        state = .loading
        if file == nil {
            guard let loaded = await Self.loadFile(attachments) else {
                state = .oneFile
                return
            }
            file = loaded
        }
        guard let session = try? store.load(), Self.accepts(origin: session.origin) else {
            state = .signIn
            return
        }
        let config = ThuisConfig(origin: session.origin, deviceName: UIDevice.current.name, language: Self.language)
        let token = ShareSessionToken(token: session.token) { [weak self] in self?.sessionEnded() }
        let client = ThuisClientFactory.make(config: config, session: token, appVersion: Self.appVersion)
        let me: Components.Schemas.Me
        do {
            me = try await client.meGet().value { try $0.ok.body.json }
        } catch let problem as ThuisProblem {
            state = problem.code == .unauthenticated ? .signInAgain : .offline
            return
        } catch {
            state = .offline
            return
        }
        guard let file else { return }
        let texts = ProblemTexts.thuis(language: Self.language)
        let context = LabelEditorContext(client: client, problemTexts: texts, account: LabelImportAccount(me: me, client: client))
        flow = LabelImportFlowModel(
            start: .data(file.data, fileName: file.name),
            context: context,
            printer: ShareExtensionPrinter.make(client: client, texts: texts, language: Self.language)
        )
        state = .importing
    }

    /// A 401 at any point: the flow stops and says so; the stored session stays (the app decides).
    private func sessionEnded() {
        flow = nil
        state = .signInAgain
    }

    /// The session's server: production, or in Debug a development server (sign-in.md, "Session
    /// sharing").
    static func accepts(origin: URL) -> Bool {
        if ThuisConfig.sameOrigin(origin, ThuisConfig.productionOrigin) { return true }
        #if DEBUG
        return ThuisConfig.isDevelopmentOrigin(origin)
        #else
        return false
        #endif
    }

    static var appVersion: String {
        let info = Bundle.main.infoDictionary
        return "\(info?["CFBundleShortVersionString"] as? String ?? "0") (\(info?["CFBundleVersion"] as? String ?? "0"))"
    }

    /// The one PDF or picture shared, with its name.
    static func loadFile(_ attachments: [NSItemProvider]) async -> (data: Data, name: String)? {
        let usable = attachments.compactMap { provider in type(of: provider).map { (provider, $0) } }
        guard usable.count == 1, let (provider, type) = usable.first else { return nil }
        guard let data = await data(from: provider, type: type), !data.isEmpty else { return nil }
        var name = provider.suggestedName ?? "label"
        if (name as NSString).pathExtension.isEmpty, let ext = type.preferredFilenameExtension { name += ".\(ext)" }
        return (data, name)
    }

    /// The provider's PDF, else its first picture type.
    static func type(of provider: NSItemProvider) -> UTType? {
        let types = provider.registeredContentTypes
        return types.first { $0.conforms(to: .pdf) } ?? types.first { $0.conforms(to: .image) }
    }

    static func data(from provider: NSItemProvider, type: UTType) async -> Data? {
        await withCheckedContinuation { continuation in
            _ = provider.loadDataRepresentation(for: type) { data, _ in
                continuation.resume(returning: data)
            }
        }
    }
}

/// The stored session's token for every request; a 401 is reported once.
private final class ShareSessionToken: SessionTokenProvider {
    let token: String
    let rejected: @MainActor @Sendable () -> Void

    init(token: String, rejected: @escaping @MainActor @Sendable () -> Void) {
        self.token = token
        self.rejected = rejected
    }

    func currentToken() async -> String? { token }

    func sessionRejected(token: String) async {
        await rejected()
    }
}
