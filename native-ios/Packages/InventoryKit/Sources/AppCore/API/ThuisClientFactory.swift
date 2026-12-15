import Foundation
import HTTPTypes
import OpenAPIRuntime
import OpenAPIURLSession
import ThuisAPI

/// Hands the current bearer token to every request (nil when signed out: the request goes
/// without one and the server answers 401).
public protocol SessionTokenProvider: Sendable {
    func currentToken() async -> String?
    /// The server answered 401 to a request that carried `token`. The session model decides what
    /// happens (docs/thuis/sign-in.md, "Lifecycle"); requests never retry on their own.
    func sessionRejected(token: String) async
}

/// Builds the one configured API client (docs/thuis/api-client.md). Every area gets its
/// `Client` from here and never builds a `Client` or a transport itself.
public enum ThuisClientFactory {
    /// The live client: URLSession (streaming), the session, the language and the app version.
    /// `connectivity` hears every request's outcome (the offline line, cache-and-sync.md).
    public static func make(
        config: ThuisConfig,
        session: any SessionTokenProvider,
        appVersion: String,
        connectivity: Connectivity? = nil,
        transport: any ClientTransport = ThuisClientFactory.liveTransport()
    ) -> Client {
        var middlewares: [any ClientMiddleware] = [
            ThuisHeadersMiddleware(language: config.language, appVersion: appVersion),
            BearerAuthMiddleware(session: session),
        ]
        if let connectivity { middlewares.append(ConnectivityMiddleware(connectivity: connectivity)) }
        return Client(
            serverURL: config.origin,
            configuration: Configuration(dateTranscoder: ThuisDateTranscoder()),
            transport: transport,
            middlewares: middlewares
        )
    }

    /// The live transport: URLSession over ``liveSession()``, never `URLSession.shared`.
    public static func liveTransport() -> URLSessionTransport {
        URLSessionTransport(configuration: .init(session: liveSession()))
    }

    /// The one session every API request goes through. No URL cache: `URLSession.shared` would
    /// keep the household's answers (items, returns, people) in `Library/Caches` on disk, out of
    /// reach of sign-out's erase and of the cache's file protection (cache-and-sync.md).
    public static func liveSession() -> URLSession {
        let configuration = URLSessionConfiguration.default
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: configuration)
    }
}

/// `Authorization: Bearer <token>`, and the 401 report.
public struct BearerAuthMiddleware: ClientMiddleware {
    let session: any SessionTokenProvider

    public init(session: any SessionTokenProvider) {
        self.session = session
    }

    public func intercept(
        _ request: HTTPRequest,
        body: HTTPBody?,
        baseURL: URL,
        operationID: String,
        next: @Sendable (HTTPRequest, HTTPBody?, URL) async throws -> (HTTPResponse, HTTPBody?)
    ) async throws -> (HTTPResponse, HTTPBody?) {
        var request = request
        let token = await session.currentToken()
        if let token { request.headerFields[.authorization] = "Bearer \(token)" }
        let (response, responseBody) = try await next(request, body, baseURL)
        if response.status == .unauthorized, let token, operationID != "identity_auth_token" {
            await session.sessionRejected(token: token)
        }
        return (response, responseBody)
    }
}

/// `Accept-Language` (the server's English fallbacks and module titles) and a `User-Agent` that
/// names the app and its version, never the device or the person.
public struct ThuisHeadersMiddleware: ClientMiddleware {
    let language: String
    let appVersion: String

    public init(language: String, appVersion: String) {
        self.language = language
        self.appVersion = appVersion
    }

    public func intercept(
        _ request: HTTPRequest,
        body: HTTPBody?,
        baseURL: URL,
        operationID: String,
        next: @Sendable (HTTPRequest, HTTPBody?, URL) async throws -> (HTTPResponse, HTTPBody?)
    ) async throws -> (HTTPResponse, HTTPBody?) {
        var request = request
        request.headerFields[.acceptLanguage] = language
        request.headerFields[.userAgent] = "Thuis-iOS/\(appVersion)"
        // The generated client writes header values URI-encoded (RFC 6570 simple style), so a
        // version's quotes would go out as `%223%22`, which the server refuses ("If-Match must be
        // a quoted version"). Versions are sent as they are: `"3"`.
        for name in [HTTPField.Name.ifMatch, .ifNoneMatch] {
            if let value = request.headerFields[name], value.contains("%"), let plain = value.removingPercentEncoding {
                request.headerFields[name] = plain
            }
        }
        return try await next(request, body, baseURL)
    }
}

/// RFC 3339 dates as the server writes them: with or without fractional seconds. Encodes with
/// milliseconds, which the server accepts.
public struct ThuisDateTranscoder: DateTranscoder {
    public init() {}

    public func encode(_ date: Date) throws -> String {
        Date.ISO8601FormatStyle(includingFractionalSeconds: true).format(date)
    }

    public func decode(_ string: String) throws -> Date {
        if let date = try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(string) { return date }
        if let date = try? Date.ISO8601FormatStyle().parse(string) { return date }
        throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "Not an RFC 3339 date: \(string)"))
    }
}
