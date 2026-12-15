import Foundation
import InventoryCore

/// Whether onboarding has been completed (06 §11.1). RN: src/services/onboarding.ts.
public struct OnboardingPreference: Sendable {
    private let preferences: any PreferenceStoring

    public init(preferences: any PreferenceStoring) {
        self.preferences = preferences
    }

    /// Completed only when the stored value is exactly "true" (RN: onboarding.ts:10-18).
    public var isCompleted: Bool {
        preferences.storedString(forKey: PreferenceKey.onboardingCompleted) == "true"
    }

    /// Writes "true", or removes the key so onboarding shows again (RN: onboarding.ts:20-30).
    public func setCompleted(_ completed: Bool) {
        if completed {
            preferences.setString("true", forKey: PreferenceKey.onboardingCompleted)
        } else {
            preferences.removeValue(forKey: PreferenceKey.onboardingCompleted)
        }
    }
}
