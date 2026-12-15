import AppCore
import Foundation
import HTTPTypes
import OpenAPIRuntime
import Synchronization
import Testing
import ThuisAPI

/// A transport that records requests and answers with a canned response.
private final class AppCoreRecordingTransport: ClientTransport {
    let requests = Mutex<[HTTPRequest]>([])
    let status: HTTPResponse.Status
    let body: String
    let contentType: String

    init(status: HTTPResponse.Status, body: String, contentType: String = "application/json") {
        self.status = status
        self.body = body
        self.contentType = contentType
    }

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        requests.withLock { $0.append(request) }
        var response = HTTPResponse(status: status)
        response.headerFields[.contentType] = contentType
        return (response, HTTPBody(self.body))
    }
}

private final class AppCoreTokenProvider: SessionTokenProvider {
    let rejected = Mutex<[String]>([])
    let token: String?

    init(token: String?) {
        self.token = token
    }

    func currentToken() async -> String? { token }
    func sessionRejected(token: String) async { rejected.withLock { $0.append(token) } }
}

private let meJSON = """
{"user":{"id":"u1","display_name":"Sam","is_admin":true,"locale":"nl"},
 "session":{"id":"s1","kind":"app"},
 "spaces":[{"id":"sp1","kind":"personal","name":"Sam","role":"owner"}],
 "permissions":["inventory.read"],
 "modules":[{"key":"inventory","title":"Voorraad","icon":"shippingbox","order":10,"home_card":true}],
 "scopes":["mine","shared","all"]}
"""

@Suite struct AppCoreClientTests {
    let config = ThuisConfig(origin: URL(string: "http://127.0.0.1:18180") ?? ThuisConfig.productionOrigin, deviceName: "Test", language: "nl")

    @Test func meCarriesTheSessionAndLanguage() async throws {
        let transport = AppCoreRecordingTransport(status: .ok, body: meJSON)
        let client = ThuisClientFactory.make(config: config, session: AppCoreTokenProvider(token: "tok"), appVersion: "0.3.0", transport: transport)
        let me = try await client.meGet().ok.body.json
        #expect(me.user.displayName == "Sam")
        #expect(me.modules.map(\.key) == ["inventory"])
        let request = try #require(transport.requests.withLock { $0.first })
        #expect(request.path == "/api/v1/me")
        #expect(request.headerFields[.authorization] == "Bearer tok")
        #expect(request.headerFields[.acceptLanguage] == "nl")
    }

    @Test func a401IsReportedOnceAndNotRetried() async throws {
        let problem = #"{"type":"about:blank","title":"Unauthorized","status":401,"detail":"","code":"unauthenticated","reason":null,"params":{}}"#
        let transport = AppCoreRecordingTransport(status: .unauthorized, body: problem, contentType: "application/problem+json")
        let session = AppCoreTokenProvider(token: "old")
        let client = ThuisClientFactory.make(config: config, session: session, appVersion: "0.3.0", transport: transport)
        let output = try await client.meGet()
        let body = try output.unauthorized.body.applicationProblemJson
        #expect(ThuisProblem(body).code == .unauthenticated)
        #expect(session.rejected.withLock { $0 } == ["old"])
        #expect(transport.requests.withLock { $0.count } == 1)
    }
}

/// The live session keeps no answers on disk: `URLSession.shared` would cache the household's
/// responses in Library/Caches, past sign-out's erase.
@Suite struct AppCoreLiveSessionTests {
    @Test func theLiveSessionHasNoURLCache() {
        let session = ThuisClientFactory.liveSession()
        #expect(session !== URLSession.shared)
        #expect(session.configuration.urlCache == nil)
        #expect(session.configuration.requestCachePolicy == .reloadIgnoringLocalCacheData)
    }
}

@Suite struct AppCoreSignInTests {
    @Test func challengeIsS256OfTheVerifier() {
        // Computed independently (Python hashlib) for this verifier.
        let request = SignInRequest(codeVerifier: "dBjftJeZ4CVP-mJ92K9qgL-_yEJy1ojRGDnBmTjSj7DQ", state: "st")
        #expect(request.codeChallenge == "LGKgtenE608LwwWS7sC3lWY1yrp-7RCnyURlKsz-S8Q")
    }

    @Test func loginURLAsksForTheAppFlow() throws {
        let request = SignInRequest(codeVerifier: "v", state: "st")
        let url = try #require(request.loginURL(origin: ThuisConfig.productionOrigin))
        let items = try #require(URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems)
        #expect(url.path() == "/auth/login")
        #expect(items.first { $0.name == "client" }?.value == "app")
        #expect(items.first { $0.name == "redirect_uri" }?.value == "thuis://auth/callback")
        #expect(items.first { $0.name == "state" }?.value == "st")
    }

    @Test func callbackNeedsTheSameState() throws {
        let request = SignInRequest(codeVerifier: "v", state: "st")
        let good = try #require(URL(string: "thuis://auth/callback?code=abc&state=st"))
        let forged = try #require(URL(string: "thuis://auth/callback?code=abc&state=other"))
        let refused = try #require(URL(string: "thuis://auth/callback?error=not_invited&state=st"))
        #expect(SignInCallback(url: good, expecting: request) == .code("abc"))
        #expect(SignInCallback(url: forged, expecting: request) == nil)
        #expect(SignInCallback(url: refused, expecting: request) == .failed(.notInvited))
    }
}

@Suite struct AppCoreHeaderTests {
    @Test func rowVersionsReadETags() {
        #expect(RowVersion(etag: "\"3\"")?.value == 3)
        #expect(RowVersion(etag: "W/\"12\"")?.value == 12)
        #expect(RowVersion(etag: "3") == nil)
        #expect(RowVersion(4).ifMatch == "\"4\"")
    }
}

@Suite struct AppCoreCacheTests {
    @Test func opensWithCoreTables() async throws {
        let cache = try ThuisCache.inMemory(schemas: [])
        try await cache.eraseAll()
        let tables = try await cache.writer.read { db in try String.fetchAll(db, sql: "SELECT name FROM sqlite_master WHERE type = 'table'") }
        #expect(tables.contains("core_owner"))
    }
}
