import AppCore
import FeatureInventory
import Foundation
import HTTPTypes
import OpenAPIRuntime
import Synchronization
import Testing
import ThuisAPI

@Suite struct FeatureInventorySkeletonTests {
    @Test func cacheSchemaRegisters() throws {
        let cache = try ThuisCache.inMemory(schemas: [InventoryCacheSchema.self])
        #expect(InventoryCacheSchema.area == "inventory")
        _ = cache
    }

    /// The reasons the server sends (Fixtures/reasons.txt, from scripts/openapi/reasons.mjs) are
    /// exactly the ones inventory writes texts for.
    @Test func reasonsMatchTheServer() throws {
        let url = try #require(Bundle.module.url(forResource: "reasons", withExtension: "txt", subdirectory: "Fixtures"))
        let server = Set(try String(contentsOf: url, encoding: .utf8).split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") })
        #expect(InventoryReasons.all == server)
    }
}

/// Answers every request with an empty last sync page and keeps the requests.
private final class FeatureInventoryRecordingTransport: ClientTransport {
    let requests = Mutex<[HTTPRequest]>([])

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        requests.withLock { $0.append(request) }
        var response = HTTPResponse(status: .ok)
        response.headerFields[.contentType] = "application/json"
        let page = #"{"reset":false,"dropped_space_ids":[],"places":[],"containers":[],"tags":[],"items":[],"item_tags":[],"photos":[],"qr_bindings":[],"departures":[],"next_page":null,"cursor":"c2"}"#
        return (response, HTTPBody(page))
    }
}

private final class FeatureInventoryToken: SessionTokenProvider {
    func currentToken() async -> String? { "tok" }
    func sessionRejected(token: String) async {}
}

/// cache-and-sync.md, "Scope": no `scope` (personal + shared) unless the admin chose All. The
/// server's `scope=mine` would leave out the shared spaces, Home included.
@Suite struct FeatureInventorySyncScopeTests {
    func firstPageQuery(_ selection: SpaceSelection) async throws -> [URLQueryItem] {
        let transport = FeatureInventoryRecordingTransport()
        let config = ThuisConfig(origin: URL(string: "http://127.0.0.1:18180") ?? ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        let client = ThuisClientFactory.make(config: config, session: FeatureInventoryToken(), appVersion: "0.3.0", transport: transport)
        _ = try await client.inventorySyncPull(query: InventorySyncRequest.firstPage(cursor: "c1", selection: selection))
        let request = try #require(transport.requests.withLock { $0.first })
        let path = try #require(request.path)
        return URLComponents(string: path)?.queryItems ?? []
    }

    @Test func mySpacesAndOneSpaceSendNoScope() async throws {
        for selection in [SpaceSelection.mySpaces, .space(id: "sp1")] {
            let items = try await firstPageQuery(selection)
            #expect(!items.contains { $0.name == "scope" })
            #expect(items.first { $0.name == "cursor" }?.value == "c1")
        }
    }

    @Test func allSendsScopeAll() async throws {
        let items = try await firstPageQuery(.all)
        #expect(items.first { $0.name == "scope" }?.value == "all")
    }
}
