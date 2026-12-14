import Foundation

/// Where a URL the app receives goes (docs/thuis/core.md, "Routing"). The app's `ThuisRouter`
/// acts on it; the decision itself lives here so it is tested on the Mac.
public enum ThuisRoute: Sendable, Hashable {
    /// `thuis://auth/callback?...`: the running sign-in's (ASWebAuthenticationSession normally
    /// takes it first).
    case signInCallback(URL)
    /// `thuis://invite/<code>`, or an invite link on the app's origin.
    case invite(code: String)
    /// A label file opened in Thuis (PDF, PNG, JPEG, HEIC): the label editor's import flow.
    case labelFile(URL)
    /// A link an area owns (`inventory://c/<token>`, `thuis://returns/...`): the features'
    /// `open(_:)`, first that returns true wins.
    case feature(URL)
    /// Anything else: nothing happens.
    case ignored

    /// File types the label import takes, by extension.
    public static let labelFileExtensions: Set<String> = ["pdf", "png", "jpg", "jpeg", "heic"]

    public init(url: URL, config: ThuisConfig) {
        if url.isFileURL {
            self = Self.labelFileExtensions.contains(url.pathExtension.lowercased()) ? .labelFile(url) : .ignored
            return
        }
        switch url.scheme?.lowercased() {
        case ThuisConfig.callbackScheme:
            let host = url.host()?.lowercased()
            let parts = url.pathComponents.filter { $0 != "/" }
            if host == "auth", parts == ["callback"] {
                self = .signInCallback(url)
            } else if host == "invite", parts.count == 1, Self.isInviteCode(parts[0]) {
                self = .invite(code: parts[0])
            } else if host == "returns" {
                self = .feature(url)
            } else {
                self = .ignored
            }
        case "inventory":
            self = .feature(url)
        case "https", "http":
            if let code = Self.inviteCode(in: url, config: config) { self = .invite(code: code) } else { self = .ignored }
        default:
            self = .ignored
        }
    }

    /// The invite code of a scanned QR payload: `https://<the app's origin>/invite/<code>` or
    /// `thuis://invite/<code>`. Nil for anything else, an invite of another server included.
    public static func inviteCode(scanned payload: String, config: ThuisConfig) -> String? {
        guard let url = URL(string: payload.trimmingCharacters(in: .whitespacesAndNewlines)) else { return nil }
        if case .invite(let code) = ThuisRoute(url: url, config: config) { return code }
        return nil
    }

    static func inviteCode(in url: URL, config: ThuisConfig) -> String? {
        guard ThuisConfig.sameOrigin(url, config.origin) else { return nil }
        let parts = url.pathComponents.filter { $0 != "/" }
        guard parts.count == 2, parts[0] == "invite", isInviteCode(parts[1]) else { return nil }
        return parts[1]
    }

    /// Invite codes are URL-safe tokens; anything with other characters is not one.
    static func isInviteCode(_ code: String) -> Bool {
        !code.isEmpty && code.count <= 256 && code.unicodeScalars.allSatisfy {
            ($0.isASCII && CharacterSet.alphanumerics.contains($0)) || $0 == "-" || $0 == "_"
        }
    }
}
