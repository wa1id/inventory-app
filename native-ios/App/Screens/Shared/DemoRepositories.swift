#if DEBUG
import Foundation
import Synchronization
import InventoryAppModels
import InventoryCore
import InventoryStorage

/// DEBUG demos only: the local repositories behind a gate that can fail a call or hold it
/// forever, for the screens' "could not be read", "not saved" and loading states without a
/// server (`AppContainer.Dependencies.repositoryOverlay`).
///
/// The gate sees every call by name (`"qr.resolveScan"`, `"containers.getById"`, …) before it
/// reaches the local repositories; it returns to let the call through, or throws.
struct DemoRepositories<Base: InventoryRepositories>: InventoryRepositories {
    typealias Gate = @Sendable (_ call: String) async throws -> Void

    let spaces: DemoSpaces<Base.Spaces>
    let containers: DemoContainers<Base.Containers>
    let items: DemoItems<Base.Items>
    let qr: DemoQr<Base.Qr>
    let search: DemoSearch<Base.Search>

    init(_ base: Base, gate: @escaping Gate) {
        spaces = DemoSpaces(base: base.spaces, gate: gate)
        containers = DemoContainers(base: base.containers, gate: gate)
        items = DemoItems(base: base.items, gate: gate)
        qr = DemoQr(base: base.qr, gate: gate)
        search = DemoSearch(base: base.search, gate: gate)
    }
}

/// The gates the demos use.
enum DemoGate {
    /// The container's overlay that puts `gate` in front of the local repositories.
    static func overlay(_ gate: @escaping DemoRepositories<LocalRepositories>.Gate) -> AppContainer.RepositoryOverlay {
        { local in DemoRepositories(local, gate: gate) }
    }

    /// What a server that does not answer reads as (`describeError`: offline).
    static let offline = HouseholdHttpError(status: 0, code: "offline")
    /// What a server that fails reads as (`describeError`: the server's problem).
    static let serverError = HouseholdHttpError(status: 500, code: "server_error")

    /// Every call fails as offline.
    static let unreachable: DemoRepositories<LocalRepositories>.Gate = { _ in throw offline }

    /// Every call waits forever.
    static let hangs: DemoRepositories<LocalRepositories>.Gate = { _ in
        try await Task.sleep(for: .seconds(3600))
        throw offline
    }

    /// Every call fails with a server error.
    static let failing: DemoRepositories<LocalRepositories>.Gate = { _ in throw serverError }

    /// Calls answer for `window` after the first one, then fail with a server error.
    static func answersFirst(for window: Duration) -> DemoRepositories<LocalRepositories>.Gate {
        let started = Mutex<ContinuousClock.Instant?>(nil)
        return { _ in
            let now = ContinuousClock.now
            let first = started.withLock { start in
                if start == nil { start = now }
                return start ?? now
            }
            if now - first > window { throw serverError }
        }
    }

    /// The calls named in `calls` wait forever (`hang`) or fail as offline; the rest go through.
    static func only(_ calls: Set<String>, hang: Bool) -> DemoRepositories<LocalRepositories>.Gate {
        { call in
            guard calls.contains(call) else { return }
            if hang { try await Task.sleep(for: .seconds(3600)) }
            throw offline
        }
    }
}

struct DemoSpaces<Base: SpacesRepository>: SpacesRepository {
    let base: Base
    let gate: @Sendable (String) async throws -> Void

    func listWithCounts() async throws -> [SpaceWithCounts] {
        try await gate("spaces.listWithCounts"); return try await base.listWithCounts()
    }

    func getById(_ id: String) async throws -> Space? {
        try await gate("spaces.getById"); return try await base.getById(id)
    }

    func create(_ input: CreateSpaceInput) async throws -> Space {
        try await gate("spaces.create"); return try await base.create(input)
    }

    func update(_ id: String, _ input: UpdateSpaceInput) async throws -> Space? {
        try await gate("spaces.update"); return try await base.update(id, input)
    }

    func deletionImpact(_ id: String) async throws -> SpaceDeletionImpact {
        try await gate("spaces.deletionImpact"); return try await base.deletionImpact(id)
    }

    func delete(_ id: String) async throws -> DeletionResult {
        try await gate("spaces.delete"); return try await base.delete(id)
    }
}

struct DemoContainers<Base: ContainersRepository>: ContainersRepository {
    let base: Base
    let gate: @Sendable (String) async throws -> Void

    func listBySpace(_ spaceId: String) async throws -> [ContainerWithCounts] {
        try await gate("containers.listBySpace"); return try await base.listBySpace(spaceId)
    }

    func getById(_ id: String) async throws -> Container? {
        try await gate("containers.getById"); return try await base.getById(id)
    }

    func getWithCounts(_ id: String) async throws -> ContainerWithCounts? {
        try await gate("containers.getWithCounts"); return try await base.getWithCounts(id)
    }

    func create(_ input: CreateContainerInput) async throws -> Container {
        try await gate("containers.create"); return try await base.create(input)
    }

    func update(_ id: String, _ input: UpdateContainerInput) async throws -> Container? {
        try await gate("containers.update"); return try await base.update(id, input)
    }

    func deletionImpact(_ id: String) async throws -> ContainerDeletionImpact {
        try await gate("containers.deletionImpact"); return try await base.deletionImpact(id)
    }

    func delete(_ id: String) async throws -> DeletionResult {
        try await gate("containers.delete"); return try await base.delete(id)
    }

    func listAllWithSpace() async throws -> [ContainerWithSpace] {
        try await gate("containers.listAllWithSpace"); return try await base.listAllWithSpace()
    }
}

struct DemoItems<Base: ItemsRepository>: ItemsRepository {
    let base: Base
    let gate: @Sendable (String) async throws -> Void

    func listByContainer(_ containerId: String) async throws -> [ItemWithContext] {
        try await gate("items.listByContainer"); return try await base.listByContainer(containerId)
    }

    func listUnsorted() async throws -> [ItemWithContext] {
        try await gate("items.listUnsorted"); return try await base.listUnsorted()
    }

    func listRecent(limit: Int) async throws -> [ItemWithContext] {
        try await gate("items.listRecent"); return try await base.listRecent(limit: limit)
    }

    func countUnsorted() async throws -> Int {
        try await gate("items.countUnsorted"); return try await base.countUnsorted()
    }

    func getById(_ id: String) async throws -> ItemWithContext? {
        try await gate("items.getById"); return try await base.getById(id)
    }

    func create(_ draft: ItemDraft) async throws -> Item {
        try await gate("items.create"); return try await base.create(draft)
    }

    func update(_ id: String, _ input: UpdateItemInput) async throws -> Item? {
        try await gate("items.update"); return try await base.update(id, input)
    }

    func getPhotos(_ itemId: String) async throws -> [ItemPhoto] {
        try await gate("items.getPhotos"); return try await base.getPhotos(itemId)
    }

    func delete(_ id: String) async throws -> DeletionResult {
        try await gate("items.delete"); return try await base.delete(id)
    }

    func countAll() async throws -> Int {
        try await gate("items.countAll"); return try await base.countAll()
    }
}

struct DemoQr<Base: QrRepository>: QrRepository {
    let base: Base
    let gate: @Sendable (String) async throws -> Void

    func resolveScan(_ raw: String) async throws -> ScanOutcome {
        try await gate("qr.resolveScan"); return try await base.resolveScan(raw)
    }

    func getByContainer(_ containerId: String) async throws -> QrBinding? {
        try await gate("qr.getByContainer"); return try await base.getByContainer(containerId)
    }

    func getByToken(_ token: String) async throws -> QrBinding? {
        try await gate("qr.getByToken"); return try await base.getByToken(token)
    }

    func bind(token: String, containerId: String) async throws -> QrBinding {
        try await gate("qr.bind"); return try await base.bind(token: token, containerId: containerId)
    }

    func createAndBind(_ containerId: String) async throws -> QrBinding {
        try await gate("qr.createAndBind"); return try await base.createAndBind(containerId)
    }

    func unbind(_ containerId: String) async throws -> Bool {
        try await gate("qr.unbind"); return try await base.unbind(containerId)
    }
}

struct DemoSearch<Base: SearchRepository>: SearchRepository {
    let base: Base
    let gate: @Sendable (String) async throws -> Void

    func search(_ rawQuery: String) async throws -> SearchResults {
        try await gate("search.search"); return try await base.search(rawQuery)
    }

    func searchSpaces(_ terms: [String]) async throws -> [LocationSearchResult] {
        try await gate("search.searchSpaces"); return try await base.searchSpaces(terms)
    }

    func searchContainers(_ terms: [String]) async throws -> [LocationSearchResult] {
        try await gate("search.searchContainers"); return try await base.searchContainers(terms)
    }
}

#endif
