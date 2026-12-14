import Foundation
import Security
import Synchronization

/// The session in the Keychain (docs/thuis/sign-in.md, "Session sharing with the share extension").
///
/// One generic password: service `com.wystudio.thuis.session`, account `current`,
/// `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, holding the JSON of ``ThuisSession`` (with its
/// origin), written **explicitly** to the shared access group
/// `4BQ3BX3UHK.com.wystudio.thuis.shared` so the share extension can read it. The app lists its own
/// group first in `keychain-access-groups`, so every other item (the build 18 recovery code, the
/// household session, the Expo-compatible items) keeps its default group and stays readable.
///
/// It works either way the shipped app is signed (release.md, "Signing"): when the shared group is
/// missing from the signature (`errSecMissingEntitlement`), the session is written to the app's
/// default group instead. Sign-in then still works on that phone; only the share extension cannot
/// see the session ("Open Thuis to sign in."). Reads and deletes are not limited to one group, so
/// whichever copy exists is found and removed, and a save first removes every other copy, so there
/// is never more than one.
///
/// Written here, not on InventoryStorage's keychain: the share extension links AppCore and may not
/// link InventoryStorage (its protected-data gate uses `UIApplication.shared`).
public final class KeychainSessionStore: SessionStore {
    /// `com.wystudio.thuis.session`.
    public static let service = "com.wystudio.thuis.session"
    /// `current`.
    public static let account = "current"
    /// The access group both the app and ThuisShare list (team prefix included).
    public static let sharedAccessGroup = "4BQ3BX3UHK.com.wystudio.thuis.shared"

    /// Where the last save went: the shared group, or the app's own (the signature lacked the
    /// shared group). Nil before the first save of this process.
    public enum Placement: Sendable, Hashable {
        case shared
        case appOnly
    }

    private let keychain: any KeychainSessionBackend
    private let accessGroup: String
    private let readsAnyGroup: Bool
    private let placement = Mutex<Placement?>(nil)

    /// The app's store: writes to the shared group (falling back to its own), reads any group.
    public convenience init() {
        self.init(backend: SecItemSessionBackend(), accessGroup: Self.sharedAccessGroup, readsAnyGroup: true)
    }

    /// The share extension's reader: only the shared group, which is the only one it has.
    public static func extensionReader() -> KeychainSessionStore {
        KeychainSessionStore(backend: SecItemSessionBackend(), accessGroup: sharedAccessGroup, readsAnyGroup: false)
    }

    /// For tests: any backend.
    public init(backend: any KeychainSessionBackend, accessGroup: String = KeychainSessionStore.sharedAccessGroup, readsAnyGroup: Bool = true) {
        keychain = backend
        self.accessGroup = accessGroup
        self.readsAnyGroup = readsAnyGroup
    }

    /// Where the last successful save of this process put the session.
    public var lastPlacement: Placement? { placement.withLock { $0 } }

    public func load() throws -> ThuisSession? {
        var query = baseQuery()
        if !readsAnyGroup { query[kSecAttrAccessGroup as String] = accessGroup }
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        let (status, data) = keychain.copyMatching(query)
        switch status {
        case errSecSuccess:
            guard let data else { return nil }
            do {
                return try Self.decoder.decode(ThuisSession.self, from: data)
            } catch {
                // An item this build cannot read (never written by it): treat as signed out and
                // leave it for a newer build rather than deleting someone's session.
                return nil
            }
        case errSecItemNotFound:
            return nil
        default:
            throw KeychainSessionError(status: status)
        }
    }

    public func save(_ session: ThuisSession) throws {
        let data = try Self.encoder.encode(session)
        // One copy only: drop whatever exists in any group first.
        _ = keychain.delete(baseQuery())
        var attributes = baseQuery()
        attributes[kSecValueData as String] = data
        attributes[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        var shared = attributes
        shared[kSecAttrAccessGroup as String] = accessGroup
        let status = keychain.add(shared)
        if status == errSecSuccess {
            placement.withLock { $0 = .shared }
            return
        }
        guard status == errSecMissingEntitlement, readsAnyGroup else {
            throw KeychainSessionError(status: status)
        }
        // The signature lacks the shared group: keep the session in the app's own default group
        // so sign-in works; the share extension will ask the person to open Thuis.
        let fallback = keychain.add(attributes)
        guard fallback == errSecSuccess else { throw KeychainSessionError(status: fallback) }
        placement.withLock { $0 = .appOnly }
    }

    public func clear() {
        // Every group the process can reach: the shared copy and a fallback copy alike.
        _ = keychain.delete(baseQuery())
    }

    private func baseQuery() -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: Self.account,
            // The data protection keychain on macOS too (the test host), as on iOS.
            kSecUseDataProtectionKeychain as String: true,
        ]
    }

    private static var encoder: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.sortedKeys]
        return encoder
    }

    private static var decoder: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}

/// A Keychain call failed with this `OSStatus` (never a secret).
public struct KeychainSessionError: Error, Sendable, Hashable, CustomStringConvertible {
    public let status: OSStatus
    public init(status: OSStatus) { self.status = status }
    public var description: String { "Keychain status \(status)" }
}

/// The three SecItem calls the store makes, so tests can stand in for the Keychain (and for a
/// signature without the shared group). Queries are `[String: Any]` dictionaries as SecItem takes.
public protocol KeychainSessionBackend: Sendable {
    func add(_ attributes: [String: Any]) -> OSStatus
    func copyMatching(_ query: [String: Any]) -> (OSStatus, Data?)
    func delete(_ query: [String: Any]) -> OSStatus
}

/// The real Keychain.
public struct SecItemSessionBackend: KeychainSessionBackend {
    public init() {}

    public func add(_ attributes: [String: Any]) -> OSStatus {
        SecItemAdd(attributes as CFDictionary, nil)
    }

    public func copyMatching(_ query: [String: Any]) -> (OSStatus, Data?) {
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        return (status, result as? Data)
    }

    public func delete(_ query: [String: Any]) -> OSStatus {
        SecItemDelete(query as CFDictionary)
    }
}
