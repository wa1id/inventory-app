import Foundation
import InventoryCore
import InventoryStorage
import Observation

/// The boot sequence, once per process (09 §3.2, 02 §8), and the gate it feeds.
///
/// Creating it does nothing (no disk or keychain I/O at process start, 09 §3.2 step 0); the
/// root view's `.task` calls ``run()``:
/// 1. wait until protected data is readable (before the first unlock after a reboot the
///    database and the RN preference manifest both fail, 02 §8 step 0);
/// 2. import the RN AsyncStorage preferences (``Steps/importLegacyPreferences``), before
///    **any** `UserDefaults` read;
/// 3. read the onboarding flag and open the database; the gate passes once both are known;
/// 4. purge the RN temporary caches once, in the background (DECISIONS U11).
///
/// The gate is ``phase``: the database error first, then the database or onboarding still
/// loading, then onboarding or the main shell (``BootGate``). Build 18 also loaded the
/// household session and the backup account here; both went with build 19 (inventory.md,
/// "Retired").
@MainActor
@Observable
public final class AppBoot {
    /// The I/O steps, injected so tests can order and fake them.
    public struct Steps: Sendable {
        /// Returns once protected data is readable (`ProtectedData.waitUntilAvailable()`).
        public var waitForProtectedData: @MainActor @Sendable () async -> Void
        /// The one-time AsyncStorage → `UserDefaults` copy (`LegacyImport().runIfNeeded()`).
        public var importLegacyPreferences: @MainActor @Sendable () -> Void
        /// Deletes the RN temporary caches once per install (`TemporaryCachePurge`). Runs in
        /// the background after the gate inputs are known.
        public var purgeTemporaryCaches: @Sendable () async -> Void

        public init(
            waitForProtectedData: @escaping @MainActor @Sendable () async -> Void,
            importLegacyPreferences: @escaping @MainActor @Sendable () -> Void,
            purgeTemporaryCaches: @escaping @Sendable () async -> Void
        ) {
            self.waitForProtectedData = waitForProtectedData
            self.importLegacyPreferences = importLegacyPreferences
            self.purgeTemporaryCaches = purgeTemporaryCaches
        }

        /// The app's steps over the standard `UserDefaults`, the real container and the real
        /// protected-data state.
        public static var live: Steps {
            Steps(
                waitForProtectedData: { await ProtectedData.waitUntilAvailable() },
                importLegacyPreferences: {
                    let summary = switch LegacyImport().runIfNeeded() {
                    case .alreadyImported: "already imported"
                    case .protectedDataUnavailable: "protected data unavailable"
                    case .failed: "failed; retried next launch"
                    case .imported(let keys): "imported \(keys.count) keys"
                    }
                    InventoryLog.boot.debug("legacy preference import: \(summary, privacy: .public)")
                },
                purgeTemporaryCaches: {
                    let removed = TemporaryCachePurge().runIfNeeded()
                    InventoryLog.boot.debug("temporary caches purged: \(removed.count, privacy: .public)")
                }
            )
        }
    }

    /// How far ``run()`` has got.
    public enum Progress: Sendable, Hashable {
        case notStarted
        /// Waiting for the first unlock.
        case waitingForProtectedData
        /// Preferences imported; the database opening.
        case loading
        /// The database open has returned (it may have failed).
        case finished
    }

    public let database: DatabaseModel
    public let onboarding: OnboardingModel
    public private(set) var progress: Progress = .notStarted

    @ObservationIgnored private let steps: Steps
    /// The boot sequence, started by the first ``run()``.
    @ObservationIgnored private var bootTask: Task<Void, Never>?
    /// The background cache purge.
    @ObservationIgnored public private(set) var cachePurgeTask: Task<Void, Never>?

    public init(database: DatabaseModel, onboarding: OnboardingModel, steps: Steps) {
        self.database = database
        self.onboarding = onboarding
        self.steps = steps
    }

    /// What the root view shows now.
    public var phase: BootGate.Phase {
        BootGate.phase(database: database.status, onboarding: onboarding.status)
    }

    /// Runs the boot sequence. Only the first call starts it; every call returns once the
    /// database open has returned. A failed database is retried
    /// from the failure screen with `DatabaseModel.retry()`, not by running boot again.
    ///
    /// The sequence runs in a task of its own: cancelling the caller (the root view's `.task`
    /// going away or restarting) neither cuts the boot short nor leaves it half done, since a
    /// later call only waits for it.
    public func run() async {
        if bootTask == nil {
            bootTask = Task { await self.sequence() }
        }
        await bootTask?.value
    }

    private func sequence() async {
        progress = .waitingForProtectedData
        await steps.waitForProtectedData()

        progress = .loading
        // Before anything reads UserDefaults, or every existing user sees onboarding again.
        steps.importLegacyPreferences()
        onboarding.load()
        await database.open()
        progress = .finished

        let purge = steps.purgeTemporaryCaches
        cachePurgeTask = Task.detached(priority: .background) { await purge() }
    }
}
