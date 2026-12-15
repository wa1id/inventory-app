import Foundation
import InventoryCore
import InventoryStorage
import Testing
@testable import InventoryAppModels

// RN `useRepositories()` (src/providers/DatabaseProvider.tsx:108-120; 09 §4.1), as build 19 has it:
// the server's repositories once set, else the local ones. Build 18's household path is gone.

@MainActor
private final class CompositionLocalSlot {
    var repositories: LocalRepositories?
}

private func compositionFreshLocal() throws -> LocalRepositories {
    let store = try DatabaseStore.inMemory()
    try store.migrate()
    return LocalRepositories(store: store)
}

@MainActor
@Suite("RepositoryProvider")
struct CompositionRepositoryProviderTests {
    @Test("nothing before the database is ready; then the local repositories")
    func local() throws {
        let slot = CompositionLocalSlot()
        let provider = RepositoryProvider(localRepositories: { slot.repositories })
        #expect(provider.repositories == nil)
        #expect(provider.localRepositories == nil)

        let local = try compositionFreshLocal()
        slot.repositories = local
        #expect(provider.repositories is LocalRepositories)
        #expect(provider.localRepositories?.store === local.store)
    }

    @Test("Thuis: the server's repositories once the database is ready; the raw local ones stay reachable")
    func server() throws {
        let slot = CompositionLocalSlot()
        let server = try compositionFreshLocal()
        let provider = RepositoryProvider(localRepositories: { slot.repositories }, server: { server })
        #expect(provider.repositories == nil)

        let local = try compositionFreshLocal()
        slot.repositories = local
        #expect((provider.repositories as? LocalRepositories)?.store === server.store)
        #expect(provider.localRepositories?.store === local.store)
    }
}
