import Foundation

/// Where the Thuis server is and how the app talks to it (docs/thuis/core.md, "Configuration").
///
/// Release builds always use ``productionOrigin``: the Info.plist key `THUISOrigin` is read only
/// in Debug builds, and only a loopback or `.local` origin is accepted there (the dev loop,
/// docs/thuis/dev-loop.md).
public struct ThuisConfig: Sendable, Hashable {
    /// The household's server.
    public static let productionOrigin = URL(string: "https://thuis.wystudio.be")
        ?? URL(fileURLWithPath: "/")

    /// The custom scheme the sign-in callback comes back on: `thuis://auth/callback`.
    public static let callbackScheme = "thuis"
    /// The full sign-in callback the server allows for `client=app`.
    public static let callbackURL = "thuis://auth/callback"

    /// The server's origin, without a trailing slash. Paths in the API document start with `/api/v1`.
    public var origin: URL
    /// What the session list shows for this phone ("Sam's iPhone"), at most 80 characters.
    public var deviceName: String
    /// The language the server writes its English fallbacks and module titles in: `nl` or `en`.
    public var language: String

    /// `ios` or `ipados`, for `POST /auth/token`'s `platform` (the session list shows it).
    public var platform: String

    public init(origin: URL = ThuisConfig.productionOrigin, deviceName: String, language: String, platform: String = "ios") {
        self.origin = origin
        self.deviceName = String(deviceName.prefix(80))
        self.language = language == "nl" ? "nl" : "en"
        self.platform = platform == "ipados" ? "ipados" : "ios"
    }

    /// Whether a Debug build may talk to `origin` instead of production: `http` or `https` on
    /// `localhost`, `127.0.0.1`, `::1` or a `.local` host. The app (``origin``) and the share
    /// extension (a stored session's origin) both check this; Release code never calls it with
    /// anything but ``productionOrigin``.
    public static func isDevelopmentOrigin(_ origin: URL) -> Bool {
        guard let scheme = origin.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = origin.host()?.lowercased() else { return false }
        return host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "[::1]" || host.hasSuffix(".local")
    }

    /// Same scheme, host and port (the default port filled in).
    public static func sameOrigin(_ a: URL, _ b: URL) -> Bool {
        func key(_ url: URL) -> String? {
            guard let scheme = url.scheme?.lowercased(), let host = url.host()?.lowercased() else { return nil }
            let port = url.port ?? (scheme == "https" ? 443 : scheme == "http" ? 80 : -1)
            return "\(scheme)://\(host):\(port)"
        }
        guard let ka = key(a), let kb = key(b) else { return false }
        return ka == kb
    }
}
