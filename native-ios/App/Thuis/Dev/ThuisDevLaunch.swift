#if DEBUG
// DEBUG only (docs/thuis/dev-loop.md): kept out of Release builds; check-release.sh asserts the
// names `ThuisDevLaunch`, `thuisDevSession` and `thuisOrigin` are absent from the Release
// binaries. Release always talks to ThuisConfig.productionOrigin.
import AppCore
import Foundation
import ThuisAPI

/// The development launch: `-thuisOrigin <url>` (or `THUISOrigin` from Config/Local.xcconfig),
/// `-thuisDevSession <token>` (a session minted with `~/thuis-dev/mint.sh`), `-demo YES`.
/// Only a development origin (`ThuisConfig.isDevelopmentOrigin`) is ever accepted.
@MainActor
enum ThuisDevLaunch {
    /// The development origin asked for, nil for production.
    static var origin: URL? {
        let argument = UserDefaults.standard.string(forKey: "thuisOrigin")
        let plist = Bundle.main.object(forInfoDictionaryKey: "THUISOrigin") as? String
        for raw in [argument, plist] {
            if let raw, let url = URL(string: raw.trimmingCharacters(in: CharacterSet(charactersIn: "/ "))),
               ThuisConfig.isDevelopmentOrigin(url) {
                return url
            }
        }
        return nil
    }

    /// `-thuisTab inventory|returns`: the tab shown after sign-in (screenshots).
    static var tab: ThuisTab? {
        UserDefaults.standard.string(forKey: "thuisTab").flatMap(ThuisModuleKey.init(rawValue:)).map { .module($0) }
    }

    /// `-thuisShow account|invite|sessions|privacy|scanner`: what opens after sign-in (screenshots).
    static var show: String? {
        UserDefaults.standard.string(forKey: "thuisShow")
    }

    /// `-demo YES`: the demo transport and the legacy demo inventory.
    static var isDemo: Bool {
        UserDefaults.standard.bool(forKey: "demo")
    }

    /// Signs in with `-thuisDevSession`, stored like a real session (with its origin) so a 401
    /// behaves as in production. False when there is none, the origin is production, or the
    /// server does not know the token (then the stored session, if any, is used as usual).
    static func signIn(container: ThuisContainer) async -> Bool {
        guard let token = UserDefaults.standard.string(forKey: "thuisDevSession"), !token.isEmpty,
              ThuisConfig.isDevelopmentOrigin(container.config.origin) else { return false }
        let probe = ThuisClientFactory.make(config: container.config, session: FixedToken(token: token), appVersion: container.appVersion)
        guard let me = try? await probe.meGet().value({ try $0.ok.body.json }) else { return false }
        let session = ThuisSession(token: token, sessionID: me.session.id, userID: me.user.id, expiresAt: nil, origin: container.config.origin)
        do {
            try await container.session.use(session)
            return true
        } catch {
            return false
        }
    }
}

/// The dev token for the one `/me` that names its person.
private struct FixedToken: SessionTokenProvider {
    let token: String
    func currentToken() async -> String? { token }
    func sessionRejected(token: String) async {}
}
#endif
