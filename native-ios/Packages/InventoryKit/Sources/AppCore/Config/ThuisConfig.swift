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

    public init(origin: URL = ThuisConfig.productionOrigin, deviceName: String, language: String) {
        self.origin = origin
        self.deviceName = String(deviceName.prefix(80))
        self.language = language == "nl" ? "nl" : "en"
    }
}
