/// What the root view shows, worked out from the two things boot waits for (RN
/// `RootNavigator`, app/_layout.tsx:104-221; 09 §2.4, §3.2 step 3; 06 §2).
///
/// In order:
/// 1. the database failed → the failure screen with Try again, **even while** onboarding is
///    still loading;
/// 2. the database or the onboarding flag is still loading → the boot view;
/// 3. otherwise onboarding or the main shell, from the onboarding status alone.
///
/// Nothing else gates: fonts are gone natively, and build 18's household session and backup
/// account went with build 19.
public enum BootGate {
    /// The root view's four states.
    public enum Phase: Sendable, Hashable {
        /// The database could not be opened: `L10n.Boot.failedTitle` / `failedBody` and
        /// `L10n.Common.tryAgain`, which calls `DatabaseModel.retry()`.
        case failed
        /// The boot view: the mark, and `L10n.Boot.opening` after `Motion.delay.bootCaption`.
        case booting
        /// The onboarding flow, as the full-screen root (not dismissible).
        case onboarding
        /// The tabs and every route.
        case main
    }

    /// The root view's state for these inputs.
    ///
    /// - Parameters:
    ///   - database: `DatabaseModel.status`.
    ///   - onboarding: `OnboardingModel.status`.
    public static func phase(
        database: DatabaseModel.Status,
        onboarding: OnboardingModel.Status
    ) -> Phase {
        if database == .failed { return .failed }
        if database == .loading || onboarding == .loading { return .booting }
        return onboarding == .completed ? .main : .onboarding
    }
}
