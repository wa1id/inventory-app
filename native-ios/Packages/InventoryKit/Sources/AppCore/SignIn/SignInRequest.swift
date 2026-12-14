import CryptoKit
import Foundation

/// One sign-in attempt's secrets: the PKCE verifier and the `state` (docs/thuis/sign-in.md).
/// Kept in memory only, for the length of one ASWebAuthenticationSession.
public struct SignInRequest: Sendable, Hashable {
    /// 43-128 characters of `[A-Za-z0-9-._~]` (RFC 7636); 64 random base64url characters here.
    public let codeVerifier: String
    /// Echoed back on the callback; anything else there is refused.
    public let state: String

    public init(codeVerifier: String, state: String) {
        self.codeVerifier = codeVerifier
        self.state = state
    }

    /// A new attempt with fresh random values.
    public static func make() -> SignInRequest {
        SignInRequest(codeVerifier: randomURLSafe(bytes: 48), state: randomURLSafe(bytes: 24))
    }

    /// `BASE64URL(SHA256(verifier))`, without padding (S256).
    public var codeChallenge: String {
        base64URL(Data(SHA256.hash(data: Data(codeVerifier.utf8))))
    }

    /// `GET /auth/login?client=app&redirect_uri=thuis://auth/callback&code_challenge=..&state=..`
    public func loginURL(origin: URL) -> URL? {
        url(origin: origin, path: "/auth/login")
    }

    /// `GET /invite/<code>?client=app&...`: an invite opened in the app goes straight to Pocket ID
    /// without the browser's Continue page.
    public func inviteURL(origin: URL, code: String) -> URL? {
        guard !code.isEmpty, code.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" }) else { return nil }
        return url(origin: origin, path: "/invite/\(code)")
    }

    private func url(origin: URL, path: String) -> URL? {
        guard var components = URLComponents(url: origin, resolvingAgainstBaseURL: false) else { return nil }
        components.path = path
        components.queryItems = [
            URLQueryItem(name: "client", value: "app"),
            URLQueryItem(name: "redirect_uri", value: ThuisConfig.callbackURL),
            URLQueryItem(name: "code_challenge", value: codeChallenge),
            URLQueryItem(name: "code_challenge_method", value: "S256"),
            URLQueryItem(name: "state", value: state),
        ]
        return components.url
    }

    private static func randomURLSafe(bytes count: Int) -> String {
        var generator = SystemRandomNumberGenerator()
        return base64URL(Data((0..<count).map { _ in UInt8.random(in: .min ... .max, using: &generator) }))
    }
}

private func base64URL(_ data: Data) -> String {
    data.base64EncodedString()
        .replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
}

/// What `thuis://auth/callback` brought back.
public enum SignInCallback: Sendable, Hashable {
    /// Exchange within 60 seconds with `POST /api/v1/auth/token`.
    case code(String)
    /// The server's `error=`; the app shows its own text for each (docs/thuis/sign-in.md).
    case failed(SignInFailure)

    /// Parses the callback against the attempt that started it. Nil when the URL is not the
    /// sign-in callback or its `state` does not match: ignore it.
    public init?(url: URL, expecting request: SignInRequest) {
        guard url.scheme == ThuisConfig.callbackScheme, url.host() == "auth", url.path() == "/callback",
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems
        else { return nil }
        let value = { (name: String) in items.first { $0.name == name }?.value }
        guard value("state") == request.state else { return nil }
        if let code = value("code"), !code.isEmpty {
            self = .code(code)
        } else {
            self = .failed(SignInFailure(rawValue: value("error") ?? "") ?? .signInFailed)
        }
    }
}

/// The callback's `error=` values (backend CONVENTIONS §10, identity).
public enum SignInFailure: String, Sendable, Hashable, CaseIterable {
    case notInvited = "not_invited"
    case inviteInvalid = "invite_invalid"
    case accountDisabled = "account_disabled"
    case accountInUse = "account_in_use"
    case wrongAccount = "wrong_account"
    case accessDenied = "access_denied"
    case expired
    case signInFailed = "sign_in_failed"
    case temporarilyUnavailable = "temporarily_unavailable"
}
