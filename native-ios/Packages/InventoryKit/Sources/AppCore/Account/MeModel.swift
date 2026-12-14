import Foundation
import Observation
import OpenAPIRuntime
import ThuisAPI

/// `GET /api/v1/me`, kept in the cache's `core_owner` row so the shell shows at once at the next
/// launch (docs/thuis/sign-in.md, "First run"). Refreshed at launch, on return to the foreground,
/// on `space.*`/`person.*` events and after a 403 (``ThuisAccount/refreshMe()``).
@MainActor
@Observable
public final class MeModel {
    /// The last `/me`, nil only before the very first one.
    public private(set) var me: Components.Schemas.Me?
    /// When ``me`` was fetched.
    public private(set) var fetchedAt: Date?
    /// The last refresh failed (offline, or the server refused): ``me`` is the cached one.
    public private(set) var lastRefreshFailed = false

    public let userID: String
    @ObservationIgnored private let client: Client
    @ObservationIgnored private let cache: ThuisCache
    @ObservationIgnored private let now: @Sendable () -> Date
    @ObservationIgnored private var refreshing: Task<Bool, Never>?

    public init(userID: String, client: Client, cache: ThuisCache, now: @escaping @Sendable () -> Date = { Date() }) {
        self.userID = userID
        self.client = client
        self.cache = cache
        self.now = now
    }

    /// The `/me` the cache holds for this person (no network).
    public func loadCached() async {
        guard me == nil, let owner = try? await cache.owner(), owner.userID == userID,
              let json = owner.meJSON, let cached = try? ThuisJSON.decoder.decode(Components.Schemas.Me.self, from: json)
        else { return }
        me = cached
        fetchedAt = owner.meFetchedAt
    }

    /// Fetches `/me` and keeps it. Returns whether it worked. A 401 is the session's business (the
    /// client's middleware reported it); anything else keeps the cached `/me`. Concurrent calls
    /// share one request.
    @discardableResult
    public func refresh() async -> Bool {
        if let refreshing { return await refreshing.value }
        let task = Task { await self.fetch() }
        refreshing = task
        let result = await task.value
        refreshing = nil
        return result
    }

    private func fetch() async -> Bool {
        do {
            let fresh = try await client.meGet().value { try $0.ok.body.json }
            guard fresh.user.id == userID else {
                // Another person's session answered (never expected): keep this person's view.
                lastRefreshFailed = true
                return false
            }
            me = fresh
            let date = now()
            fetchedAt = date
            lastRefreshFailed = false
            if let json = try? ThuisJSON.encoder.encode(fresh) {
                try? await cache.storeMe(json, userID: userID, at: date)
            }
            return true
        } catch {
            lastRefreshFailed = true
            return false
        }
    }

    /// Sets `/me` directly (tests, demo).
    public func apply(_ me: Components.Schemas.Me) {
        self.me = me
        fetchedAt = now()
    }
}

/// JSON as the server writes it: RFC 3339 dates with or without fractions (``ThuisDateTranscoder``).
/// For what the app stores itself (the cached `/me`, returns' cached pages).
public enum ThuisJSON {
    public static var decoder: JSONDecoder {
        let decoder = JSONDecoder()
        let transcoder = ThuisDateTranscoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            try transcoder.decode(decoder.singleValueContainer().decode(String.self))
        }
        return decoder
    }

    public static var encoder: JSONEncoder {
        let encoder = JSONEncoder()
        let transcoder = ThuisDateTranscoder()
        encoder.dateEncodingStrategy = .custom { date, encoder in
            var container = encoder.singleValueContainer()
            try container.encode(transcoder.encode(date))
        }
        encoder.outputFormatting = [.sortedKeys]
        return encoder
    }
}
