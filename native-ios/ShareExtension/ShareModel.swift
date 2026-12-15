import AppCore
import Foundation
import LabelEditor
import Observation
import ThuisAPI
import UIKit
import UniformTypeIdentifiers

/// What the share extension does before the import flow (label-editor.md, "Share extension"):
/// takes the one shared PDF or picture as a file (never its bytes in memory: an extension has
/// about 120 MB), reads the session the app stored in the shared Keychain group (never writing
/// it), checks that it belongs to this build's server, and asks `/me` for the spaces and rights.
/// It holds no cache.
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
        /// `/me` did not answer at all: offline.
        case offline
        /// Thuis answered `/me` with a refusal (restarting, 502, 403, ...): its words, and Try again.
        case refused(String)
        case importing
    }

    private(set) var state: State = .loading
    private(set) var flow: LabelImportFlowModel?
    @ObservationIgnored private let attachments: [NSItemProvider]
    @ObservationIgnored private let store: any SessionStore
    /// The shared file, copied into the extension's own folder.
    @ObservationIgnored private var file: URL?

    init(attachments: [NSItemProvider], store: any SessionStore = KeychainSessionStore.extensionReader()) {
        self.attachments = attachments
        self.store = store
    }

    /// The app's language, as the app chooses it.
    static var language: String { Bundle.main.preferredLocalizations.first == "nl" ? "nl" : "en" }

    func start() async {
        state = .loading
        if file == nil {
            guard let copied = await LabelShare.copyFile(from: attachments) else {
                state = .oneFile
                return
            }
            file = copied
        }
        guard let session = try? store.load(), Self.accepts(origin: session.origin) else {
            state = .signIn
            return
        }
        let config = ThuisConfig(origin: session.origin, deviceName: UIDevice.current.name, language: Self.language)
        let token = ShareSessionToken(token: session.token) { [weak self] in self?.sessionEnded() }
        let client = ThuisClientFactory.make(config: config, session: token, appVersion: Self.appVersion)
        let texts = ProblemTexts.thuis(language: Self.language)
        let me: Components.Schemas.Me
        do {
            me = try await client.meGet().value { try $0.ok.body.json }
        } catch {
            switch LabelShare.stop(for: error, texts: texts) {
            case .signInAgain: state = .signInAgain
            case .offline: state = .offline
            case .refused(let text): state = .refused(text)
            }
            return
        }
        guard let file else { return }
        let context = LabelEditorContext(client: client, problemTexts: texts, account: LabelImportAccount(me: me, client: client))
        flow = LabelImportFlowModel(
            start: .file(file, isInboxCopy: false),
            context: context,
            printer: ShareExtensionPrinter.make(client: client, texts: texts, language: Self.language)
        )
        state = .importing
    }

    /// The extension closes: its copy of the shared file goes.
    func finish() {
        flow = nil
        file = nil
        LabelShare.discard()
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
