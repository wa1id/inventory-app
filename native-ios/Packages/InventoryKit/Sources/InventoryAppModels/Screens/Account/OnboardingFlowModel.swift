import Observation
import InventoryCore
import InventoryStrings

// RN: app/onboarding.tsx (06 §11.2). The gate's flag is OnboardingModel's (06 §11.1).

/// The first screen on a new phone (RN `OnboardingScreen`), as Thuis has it (inventory.md,
/// "Screens that change"): Welcome explains the server, the copy on the phone, Quick Snap and
/// labels, and offers only Start. Signing in already happened. Short and replayable from the
/// Inventory settings.
///
/// Finishing calls ``OnboardingModel/complete()``, which flips the root gate to the main shell by
/// itself; there is no navigation call. Build 18's Join step, "Use this phone on its own" and
/// "You are in" went with the household.
@MainActor
@Observable
public final class OnboardingFlowModel {
    /// RN `onboarding_finished.outcome`; Start always completes.
    public enum Outcome: String, Sendable, Hashable {
        case completed
    }

    @ObservationIgnored private let onboarding: OnboardingModel
    @ObservationIgnored private let telemetry: TelemetryReporter
    @ObservationIgnored private var finishing = false

    public init(onboarding: OnboardingModel, telemetry: TelemetryReporter = .shared) {
        self.onboarding = onboarding
        self.telemetry = telemetry
    }

    /// What Welcome lists, in the order she will meet them.
    public static let thuisFacts: [String] = [
        L10n.Inventory.Onboarding.server,
        L10n.Inventory.Onboarding.offline,
        L10n.Inventory.Onboarding.quickSnap,
        L10n.Inventory.Onboarding.labels,
    ]

    /// "Start": finishes as completed, at Welcome.
    public func start() {
        finish(.completed, step: 0)
    }

    /// RN `finish(outcome, step)`: once only; the gate flips first (the status, then storage),
    /// then `onboarding_finished {outcome, step}` is logged.
    private func finish(_ outcome: Outcome, step: Int) {
        guard !finishing else { return }
        finishing = true
        onboarding.complete()
        telemetry.event("onboarding_finished", ["outcome": .string(outcome.rawValue), "step": .int(step)])
    }
}
