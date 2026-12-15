import AppCore
import Foundation
import GRDB
import InventoryTestSupport
import Testing
import ThuisAPI

/// `/me` from recorded server responses (`Fixtures/me_get.admin.json`: Walid, the admin, in his
/// own space, Garage and House; `me_get.member.json`: Dev Returns, an editor in House).
@MainActor
@Suite struct AppCoreMeModelTests {
    @Test("the admin's /me: tabs in the server's order, All spaces offered, writes everywhere")
    func admin() throws {
        let me = try AppCoreFixtures.me("me_get.admin")
        #expect(me.user.isAdmin)
        #expect(ThuisModule.tabs(from: me).map(\.key) == [.inventory, .returns])
        let options = SpaceSwitcherModel.options(for: me)
        #expect(options.first?.selection == .mySpaces)
        #expect(options.last?.selection == .all)
        #expect(options.dropFirst().first?.title == me.personalSpace?.name)
        #expect(me.writableSpaces(for: "inventory.write").count == me.spaces.count)
    }

    @Test("a member's /me: no All spaces, writes only where an editor or owner")
    func member() throws {
        let me = try AppCoreFixtures.me("me_get.member")
        #expect(!me.user.isAdmin)
        let options = SpaceSwitcherModel.options(for: me)
        #expect(!options.contains { $0.selection == .all })
        #expect(options.count == me.spaces.count + 1)
        #expect(me.holds("returns.print"))
        #expect(!me.holds("platform.admin"))
    }

    @Test("unknown module keys and repeats are left out; order follows `order`")
    func tabsFromModules() throws {
        var me = try AppCoreFixtures.me("me_get.member")
        let entry = me.modules[0]
        me.modules = [
            .init(homeCard: false, icon: "r", key: "returns", order: 20, title: "R"),
            .init(homeCard: true, icon: "x", key: "garden", order: 5, title: "G"),
            entry,
            entry,
        ]
        #expect(ThuisModule.tabs(from: me).map(\.key) == [.inventory, .returns])
        me.modules = []
        #expect(ThuisModule.tabs(from: me).isEmpty)
    }

    @Test("a refresh is kept in the cache for this person only, and shown at once next launch")
    func cachesMe() async throws {
        let json = try AppCoreFixtures.text("me_get.admin")
        let me = try AppCoreFixtures.me("me_get.admin")
        let transport = AppCoreScriptedTransport(["me_get": [.ok(json)]])
        let cache = try ThuisCache.inMemory(schemas: [])
        #expect(try await cache.adopt(userID: me.user.id) == false)
        let model = MeModel(userID: me.user.id, client: AppCoreFixtures.client(transport), cache: cache)
        #expect(await model.refresh())
        #expect(model.me == me)
        let again = MeModel(userID: me.user.id, client: AppCoreFixtures.client(AppCoreScriptedTransport()), cache: cache)
        await again.loadCached()
        #expect(again.me == me)
        let other = MeModel(userID: "someone-else", client: AppCoreFixtures.client(AppCoreScriptedTransport()), cache: cache)
        await other.loadCached()
        #expect(other.me == nil)
    }

    @Test("offline keeps the cached /me and says the refresh failed")
    func offline() async throws {
        let me = try AppCoreFixtures.me("me_get.admin")
        let cache = try ThuisCache.inMemory(schemas: [])
        _ = try await cache.adopt(userID: me.user.id)
        let model = MeModel(userID: me.user.id, client: AppCoreFixtures.client(AppCoreScriptedTransport(["me_get": [.failure]])), cache: cache)
        model.apply(me)
        #expect(await model.refresh() == false)
        #expect(model.lastRefreshFailed)
        #expect(model.me == me)
    }
}

/// Account's Passkeys row follows `/me`'s `account_url` (sign-in.md, "Passkeys"). Recorded:
/// `me_get.with_account_url.json` from a server that signs in through Pocket ID (issuer
/// `http://localhost:18181`, as dev-loop.md's flow B), `me_get.without_account_url.json` from the
/// shared dev server, which has none (`null`); `me_get.member.json` predates the field.
@MainActor
@Suite struct AppCoreAccountPageTests {
    @Test("a server that signs in through Pocket ID names the account page: Account offers Passkeys")
    func withAccountURL() throws {
        let me = try AppCoreFixtures.me("me_get.with_account_url")
        #expect(me.accountUrl == "http://localhost:18181/settings/account")
        #expect(me.accountPage == URL(string: "http://localhost:18181/settings/account"))
    }

    @Test("without Pocket ID the page is null, and a /me without the field reads the same: no Passkeys")
    func withoutAccountURL() throws {
        let me = try AppCoreFixtures.me("me_get.without_account_url")
        #expect(me.accountUrl == nil)
        #expect(me.accountPage == nil)
        #expect(try AppCoreFixtures.text("me_get.without_account_url").contains(#""account_url": null"#))
        #expect(try AppCoreFixtures.me("me_get.member").accountPage == nil)
    }

    @Test("a value a browser session cannot open is no page")
    func notAWebAddress() throws {
        var me = try AppCoreFixtures.me("me_get.with_account_url")
        for value in ["", "settings/account", "thuis://auth/callback", "mailto:someone@example.com", "https://"] {
            me.accountUrl = value
            #expect(me.accountPage == nil, "\(value)")
        }
        me.accountUrl = "https://auth.wystudio.be/settings/account"
        #expect(me.accountPage?.host() == "auth.wystudio.be")
    }

    @Test("the page is kept with the cached /me, so the row shows at the next launch before the network")
    func keptInTheCache() async throws {
        let json = try AppCoreFixtures.text("me_get.with_account_url")
        let me = try AppCoreFixtures.me("me_get.with_account_url")
        let cache = try ThuisCache.inMemory(schemas: [])
        _ = try await cache.adopt(userID: me.user.id)
        let model = MeModel(userID: me.user.id, client: AppCoreFixtures.client(AppCoreScriptedTransport(["me_get": [.ok(json)]])), cache: cache)
        #expect(await model.refresh())
        let next = MeModel(userID: me.user.id, client: AppCoreFixtures.client(AppCoreScriptedTransport()), cache: cache)
        await next.loadCached()
        #expect(next.me?.accountPage == me.accountPage)
        #expect(next.me?.accountPage != nil)
    }
}

@MainActor
@Suite struct AppCoreSpaceSwitcherTests {
    @Test("the choice is kept per person; a space that left /me falls back to My spaces once")
    func persistsAndFallsBack() throws {
        let suite = try TemporaryDefaults(prefix: "appcore.switcher")
        var me = try AppCoreFixtures.me("me_get.admin")
        let garage = try #require(me.spaces.first { $0.name == "Garage" })
        let switcher = SpaceSwitcherModel(userID: me.user.id, defaults: suite.defaults)
        #expect(switcher.selection == .mySpaces)
        let option = try #require(SpaceSwitcherModel.options(for: me).first { $0.selection == .space(id: garage.id) })
        switcher.choose(option)
        #expect(switcher.title(for: me) == "Garage")
        #expect(SpaceSwitcherModel(userID: me.user.id, defaults: suite.defaults).selection == .space(id: garage.id))
        #expect(SpaceSwitcherModel(userID: "another", defaults: suite.defaults).selection == .mySpaces)
        #expect(switcher.reconcile(with: me) == nil)
        me.spaces.removeAll { $0.id == garage.id }
        #expect(switcher.reconcile(with: me) == "Garage")
        #expect(switcher.selection == .mySpaces)
        #expect(switcher.reconcile(with: me) == nil)
    }

    @Test("All without the all scope falls back too; viewers see View only")
    func allAndViewOnly() throws {
        let suite = try TemporaryDefaults(prefix: "appcore.switcher")
        let admin = try AppCoreFixtures.me("me_get.admin")
        var member = try AppCoreFixtures.me("me_get.member")
        let switcher = SpaceSwitcherModel(userID: member.user.id, defaults: suite.defaults)
        let all = try #require(SpaceSwitcherModel.options(for: admin).last)
        switcher.choose(all)
        #expect(switcher.reconcile(with: member) != nil)
        #expect(switcher.selection == .mySpaces)
        member.spaces[member.spaces.count - 1].role = .viewer
        #expect(SpaceSwitcherModel.options(for: member).last?.detail != nil)
    }
}

@Suite struct AppCoreCacheFilesTests {
    private func temporaryRoot() -> URL {
        FileManager.default.temporaryDirectory.appending(path: "appcore-\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    @Test("another person's sign-in erases the cache and keeps every local data folder")
    func adoptErasesCacheKeepsDrafts() async throws {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let files = ThuisFiles(root: root)
        let cache = try files.openCache(schemas: [])
        let first = "01a2763b-2312-7906-9a56-ada759d7a19f"
        let second = "01a2763b-2312-7906-9a56-ada759d7a19e"
        let drafts = try files.localDataDirectory(for: first)
        try Data("draft".utf8).write(to: drafts.appending(path: "draft.json"))
        #expect(try await cache.adopt(userID: first) == false)
        try await cache.storeMe(Data("{}".utf8), userID: first, at: Date())
        #expect(try await cache.adopt(userID: first) == false)
        #expect(try await cache.owner()?.meJSON != nil)
        #expect(try await cache.adopt(userID: second) == true)
        #expect(try await cache.owner()?.userID == second)
        #expect(try await cache.owner()?.meJSON == nil)
        #expect(FileManager.default.fileExists(atPath: drafts.appending(path: "draft.json").path))
        let values = try files.cacheURL.resourceValues(forKeys: [.isExcludedFromBackupKey])
        #expect(values.isExcludedFromBackup == true)
    }

    @Test("a damaged cache file is made again; a user id that is not a UUID is refused")
    func damagedFile() throws {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let files = ThuisFiles(root: root)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try Data("not a database".utf8).write(to: files.cacheURL)
        _ = try files.openCache(schemas: [])
        #expect(throws: ThuisFilesError.self) { try files.localDataDirectory(for: "../x") }
    }

    @Test("a cache nobody owns is erased before the next person uses it (a late write after sign-out)")
    func adoptErasesAnOwnerlessCache() async throws {
        let cache = try ThuisCache.inMemory(schemas: [ProbeCacheSchema.self])
        let first = "01a2763b-2312-7906-9a56-ada759d7a19f"
        let second = "01a2763b-2312-7906-9a56-ada759d7a19e"
        try await cache.adopt(userID: first)
        // Sign-out erases; a page of the first person's sync lands afterwards.
        try await cache.eraseAll()
        try await cache.writer.write { db in try db.execute(sql: "INSERT INTO probe_rows (x) VALUES ('first')") }
        #expect(try await cache.owner() == nil)
        #expect(try await cache.adopt(userID: second) == false)
        #expect(try await cache.writer.read { db in try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM probe_rows") } == 0)
        // The same person again keeps what is theirs.
        try await cache.writer.write { db in try db.execute(sql: "INSERT INTO probe_rows (x) VALUES ('second')") }
        try await cache.adopt(userID: second)
        #expect(try await cache.writer.read { db in try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM probe_rows") } == 1)
    }

    @Test("a file a newer build migrated is made again")
    func newerBuildsFileIsMadeAgain() async throws {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let files = ThuisFiles(root: root)
        let first = "01a2763b-2312-7906-9a56-ada759d7a19f"
        do {
            let cache = try files.openCache(schemas: [ProbeCacheSchema.self])
            try await cache.adopt(userID: first)
            try await cache.writer.write { db in
                try db.execute(sql: "INSERT INTO grdb_migrations (identifier) VALUES ('probe.2-from-a-newer-build')")
            }
        }
        let reopened = try files.openCache(schemas: [ProbeCacheSchema.self])
        #expect(try await reopened.owner() == nil)
        let known = try await reopened.writer.read { db in try String.fetchAll(db, sql: "SELECT identifier FROM grdb_migrations") }
        #expect(!known.contains("probe.2-from-a-newer-build"))
    }

    @Test("SQLite's -wal and -shm beside the cache are excluded from backup too")
    func walAndShmLeaveTheBackup() async throws {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let files = ThuisFiles(root: root)
        let cache = try files.openCache(schemas: [ProbeCacheSchema.self])
        try await cache.adopt(userID: "01a2763b-2312-7906-9a56-ada759d7a19f")
        for suffix in ["-wal", "-shm"] {
            let url = URL(fileURLWithPath: files.cacheURL.path + suffix)
            #expect(FileManager.default.fileExists(atPath: url.path))
            #expect(try url.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup == true)
        }
    }

    @Test("core's schema listed again changes nothing")
    func coreSchemaOnce() throws {
        _ = try ThuisCache.inMemory(schemas: [CoreCacheSchema.self, CoreCacheSchema.self])
    }

    @Test("the legacy inventory counts only when it has rows; the file is never changed")
    func legacyProbe() throws {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let file = root.appending(path: "inventory.db")
        #expect(LegacyInventoryProbe.hasInventory(at: file) == false)
        let queue = try DatabaseQueue(path: file.path)
        try queue.write { db in try db.execute(sql: "CREATE TABLE items (id TEXT PRIMARY KEY)") }
        try queue.close()
        let before = try Data(contentsOf: file)
        #expect(LegacyInventoryProbe.hasInventory(at: file) == false)
        let again = try DatabaseQueue(path: file.path)
        try again.write { db in try db.execute(sql: "INSERT INTO items (id) VALUES ('i1')") }
        try again.close()
        let filled = try Data(contentsOf: file)
        #expect(LegacyInventoryProbe.hasInventory(at: file))
        #expect(try Data(contentsOf: file) == filled)
        #expect(before != filled)
    }

    @Test("build 18's own drop zone is not inventory: only the person's places, boxes and items count")
    func legacyProbeSkipsTheSystemDropZone() throws {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let file = root.appending(path: "inventory.db")
        // What build 18's migration 3 leaves on every phone that opened the app once.
        let queue = try DatabaseQueue(path: file.path)
        try queue.write { db in
            try db.execute(sql: """
                CREATE TABLE spaces (id TEXT PRIMARY KEY, name TEXT, kind TEXT NOT NULL DEFAULT 'normal');
                CREATE TABLE containers (id TEXT PRIMARY KEY, space_id TEXT, kind TEXT NOT NULL DEFAULT 'normal');
                CREATE TABLE items (id TEXT PRIMARY KEY, container_id TEXT);
                INSERT INTO spaces (id, name, kind) VALUES ('drop-zone-space', 'Drop zone', 'system');
                INSERT INTO containers (id, space_id, kind) VALUES ('drop-zone', 'drop-zone-space', 'system');
                """)
        }
        try queue.close()
        #expect(LegacyInventoryProbe.hasInventory(at: file) == false)

        let place = try DatabaseQueue(path: file.path)
        try place.write { db in try db.execute(sql: "INSERT INTO spaces (id, name) VALUES ('s1', 'Garage')") }
        try place.close()
        #expect(LegacyInventoryProbe.hasInventory(at: file))

        let snap = try DatabaseQueue(path: file.path)
        try snap.write { db in
            try db.execute(sql: "DELETE FROM spaces WHERE id = 's1'")
            try db.execute(sql: "INSERT INTO items (id, container_id) VALUES ('i1', 'drop-zone')")
        }
        try snap.close()
        #expect(LegacyInventoryProbe.hasInventory(at: file), "a Quick Snap waiting in the drop zone is the person's")
    }
}

/// A Keychain stand-in: one item per (group or default), with the status to answer adds in the
/// shared group.
private final class AppCoreFakeKeychain: KeychainSessionBackend, @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String: Data] = [:]
    let sharedStatus: OSStatus

    init(sharedStatus: OSStatus = errSecSuccess) {
        self.sharedStatus = sharedStatus
    }

    var groups: [String] { lock.withLock { items.keys.sorted() } }

    func add(_ attributes: [String: Any]) -> OSStatus {
        lock.withLock {
            let group = attributes[kSecAttrAccessGroup as String] as? String ?? "default"
            if group != "default", sharedStatus != errSecSuccess { return sharedStatus }
            items[group] = attributes[kSecValueData as String] as? Data
            return errSecSuccess
        }
    }

    func copyMatching(_ query: [String: Any]) -> (OSStatus, Data?) {
        lock.withLock {
            let data: Data? = if let group = query[kSecAttrAccessGroup as String] as? String { items[group] } else { items.values.first }
            return data.map { (errSecSuccess, $0) } ?? (errSecItemNotFound, nil)
        }
    }

    func delete(_ query: [String: Any]) -> OSStatus {
        lock.withLock {
            if let group = query[kSecAttrAccessGroup as String] as? String { items[group] = nil } else { items = [:] }
            return errSecSuccess
        }
    }
}

@Suite struct AppCoreKeychainSessionStoreTests {
    let session = ThuisSession(token: "t", sessionID: "s", userID: "u", expiresAt: nil, origin: ThuisConfig.productionOrigin)

    @Test("the session goes to the shared group, one copy, read back by the extension")
    func sharedGroup() throws {
        let keychain = AppCoreFakeKeychain()
        let store = KeychainSessionStore(backend: keychain)
        try store.save(session)
        try store.save(session)
        #expect(keychain.groups == [KeychainSessionStore.sharedAccessGroup])
        #expect(store.lastPlacement == .shared)
        #expect(try store.load() == session)
        let reader = KeychainSessionStore(backend: keychain, readsAnyGroup: false)
        #expect(try reader.load() == session)
        store.clear()
        #expect(try store.load() == nil)
    }

    @Test("a signature without the shared group keeps the session in the app's own group")
    func missingEntitlement() throws {
        let keychain = AppCoreFakeKeychain(sharedStatus: errSecMissingEntitlement)
        let store = KeychainSessionStore(backend: keychain)
        try store.save(session)
        #expect(keychain.groups == ["default"])
        #expect(store.lastPlacement == .appOnly)
        #expect(try store.load() == session)
        let reader = KeychainSessionStore(backend: keychain, readsAnyGroup: false)
        #expect(throws: (any Error).self) { try reader.save(session) }
    }
}

/// An area with one table, to see what erasing and adopting do to an area's rows.
private enum ProbeCacheSchema: CacheSchema {
    static let area = "probe"

    static func registerMigrations(in migrator: inout DatabaseMigrator) {
        migrator.registerMigration("probe.1-rows") { db in
            try db.execute(sql: "CREATE TABLE probe_rows (x TEXT)")
        }
    }

    static func erase(_ db: Database) throws {
        try db.execute(sql: "DELETE FROM probe_rows")
    }
}
