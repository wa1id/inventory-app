import Foundation
import ThuisAPI

/// A computer that shows the admin site's QR code and waits for the admin's phone
/// (docs/thuis/sign-in.md, "The admin site on a computer").
public struct BrowserSignIn: Sendable, Hashable, Identifiable {
    /// The scanned code. Works once, for five minutes.
    public let code: String
    /// "Chrome on Mac": shown before approving.
    public let browser: String

    public var id: String { code }

    public init(code: String, browser: String) {
        self.code = code
        self.browser = browser
    }

    /// Asks which browser shows `code`. Changes nothing. Throws ``ThuisProblem`` for a code that
    /// does not work, or the transport's error.
    public static func look(code: String, client: Client) async throws -> BrowserSignIn {
        let asking = try await client.identityBrowserSignInLook(body: .json(.init(code: code))).value { try $0.ok.body.json }
        return BrowserSignIn(code: code, browser: asking.browser)
    }

    /// Signs that browser in as the person of this phone.
    public func approve(client: Client) async throws {
        try await client.identityBrowserSignInApprove(body: .json(.init(code: code))).value { _ = try $0.noContent }
    }
}
