import Foundation

/// Where a URL the app receives goes (docs/thuis/core.md, "Routing"). The app's `ThuisRouter`
/// acts on it; the decision itself lives here so it is tested on the Mac.
public enum ThuisRoute: Sendable, Hashable {
    /// `thuis://invite/<code>`, or an invite link on the app's origin.
    case invite(code: String)
    /// `thuis://sign-in/<code>`, or that link on the app's origin: a computer that shows the
    /// admin site's QR code.
    case browserSignIn(code: String)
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
        case ThuisConfig.scheme:
            let host = url.host()?.lowercased()
            let parts = url.pathComponents.filter { $0 != "/" }
            if host == "returns" {
                self = .feature(url)
            } else if let host {
                self = Self.code([host] + parts) ?? .ignored
            } else {
                self = .ignored
            }
        case "inventory":
            self = .feature(url)
        case "https", "http":
            let parts = url.pathComponents.filter { $0 != "/" }
            self = ThuisConfig.sameOrigin(url, config.origin) ? Self.code(parts) ?? .ignored : .ignored
        default:
            self = .ignored
        }
    }

    /// What a QR code scanned on the sign-in screen or in Account is: an invite or a computer's
    /// sign-in, from this household's server or as a `thuis://` link. Nil for anything else, a
    /// code of another server included.
    public static func scanned(_ payload: String, config: ThuisConfig) -> ThuisRoute? {
        guard let url = URL(string: payload.trimmingCharacters(in: .whitespacesAndNewlines)) else { return nil }
        let route = ThuisRoute(url: url, config: config)
        switch route {
        case .invite, .browserSignIn: return route
        case .labelFile, .feature, .ignored: return nil
        }
    }

    /// `["invite", <code>]` and `["sign-in", <code>]`.
    private static func code(_ parts: [String]) -> ThuisRoute? {
        guard parts.count == 2, isCode(parts[1]) else { return nil }
        switch parts[0] {
        case "invite": return .invite(code: parts[1])
        case "sign-in": return .browserSignIn(code: parts[1])
        default: return nil
        }
    }

    /// Codes are URL-safe tokens; anything with other characters is not one.
    static func isCode(_ code: String) -> Bool {
        !code.isEmpty && code.count <= 256 && code.unicodeScalars.allSatisfy {
            ($0.isASCII && CharacterSet.alphanumerics.contains($0)) || $0 == "-" || $0 == "_"
        }
    }
}
