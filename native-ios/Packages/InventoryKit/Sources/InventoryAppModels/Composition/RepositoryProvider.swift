import Observation
import InventoryCore
import InventoryStorage

/// The repositories screens read and write through (RN `useRepositories()`,
/// src/providers/DatabaseProvider.tsx:108-120; 09 §4.1).
///
/// - Thuis (build 19): the server's repositories over the cache (docs/thuis/inventory.md,
///   "The port").
/// - Without a server (the package tests and the DEBUG demos): the local SQLite repositories, or
///   a demo's overlay on them (reads that fail or never answer).
/// - Before the database is ready: nil (RN threw).
///
/// Computed on every read, so a view that reads ``repositories`` follows the database's state.
/// Build 18's household repositories and their local shadow went with build 19.
@MainActor
@Observable
public final class RepositoryProvider {
    @ObservationIgnored private let local: @MainActor () -> LocalRepositories?
    /// The server's repositories (or a demo's overlay), the only ones once set.
    @ObservationIgnored private let server: (@MainActor () -> (any InventoryRepositories)?)?

    /// - Parameters:
    ///   - localRepositories: the local repositories once the database is open, nil before
    ///     (the database model's state).
    ///   - server: Thuis's repositories, or a demo's overlay; nil keeps the local ones.
    public init(
        localRepositories: @escaping @MainActor () -> LocalRepositories?,
        server: (@MainActor () -> (any InventoryRepositories)?)? = nil
    ) {
        self.local = localRepositories
        self.server = server
    }

    /// The raw local repositories (RN `useDatabase().state.repos`).
    public var localRepositories: LocalRepositories? {
        local()
    }

    /// The server's repositories in Thuis, else the local ones; nil until the database is ready.
    public var repositories: (any InventoryRepositories)? {
        guard let local = local() else { return nil }
        if let server { return server() }
        return local
    }
}
