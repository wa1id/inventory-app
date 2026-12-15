import Foundation
import Testing
@testable import InventoryStorage

struct StringVector<Expected: Decodable & Sendable>: Decodable, Sendable, CustomTestStringConvertible {
    let input: String
    let expected: Expected
    var stored: String? { input == "<absent>" ? nil : input }
    var testDescription: String { input.debugDescription }
}

@Suite("OnboardingPreference (onboarding.ts)")
struct OnboardingPreferenceTests {
    @Test("completed only for exactly \"true\" (TS vectors)")
    func vectors() throws {
        for vector in try AdoptionFixtures.decode([StringVector<Bool>].self, from: "onboarding-vectors.json") {
            let preferences = InMemoryPreferences(vector.stored.map { [PreferenceKey.onboardingCompleted: $0] } ?? [:])
            #expect(OnboardingPreference(preferences: preferences).isCompleted == vector.expected, "\(vector.input)")
        }
    }

    @Test("complete writes \"true\"; replay removes the key")
    func writes() {
        let preferences = InMemoryPreferences()
        let onboarding = OnboardingPreference(preferences: preferences)
        onboarding.setCompleted(true)
        #expect(preferences.values == [PreferenceKey.onboardingCompleted: "true"])
        #expect(onboarding.isCompleted)
        onboarding.setCompleted(false)
        #expect(preferences.values.isEmpty)
        #expect(!onboarding.isCompleted)
    }
}
