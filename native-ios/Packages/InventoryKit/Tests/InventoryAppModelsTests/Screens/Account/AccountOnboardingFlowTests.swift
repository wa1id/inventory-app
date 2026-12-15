import InventoryCore
import InventoryStorage
import InventoryTestSupport
import Testing
@testable import InventoryAppModels

// RN has no tests for app/onboarding.tsx; these pin 06 §11.2 as Thuis has it (inventory.md,
// "Screens that change"). The completion store's own rules (status before storage, read failure
// → pending) are OnboardingModelTests.

/// A booted preview container on onboarding, with its flow's telemetry recorded.
@MainActor
private func accountOnboarding() async throws -> (AppContainer, OnboardingFlowModel, RecordingTelemetry) {
    let app = AppContainer.preview(seed: false, onboardingCompleted: false)
    await app.boot.run()
    let telemetry = RecordingTelemetry()
    let flow = OnboardingFlowModel(onboarding: app.onboarding, telemetry: TelemetryReporter(sink: telemetry))
    return (app, flow, telemetry)
}

@MainActor
@Suite("Onboarding steps (app/onboarding.tsx)", .serialized, .timeLimit(.minutes(1)))
struct AccountOnboardingFlowTests {
    @Test("Welcome lists the server, the copy, Quick Snap and labels, and Start finishes it")
    func thuisWelcome() async throws {
        let (app, flow, telemetry) = try await accountOnboarding()
        #expect(app.onboarding.status == .pending)
        #expect(OnboardingFlowModel.thuisFacts == [
            "Your things are kept in Thuis, shared with the people in each space.",
            "This phone keeps a copy, so you can look things up without internet.",
            "Quick Snap: take the photos now, add the details later.",
            "Print a label for a box. Scan it to see what is inside.",
        ])
        #expect(!OnboardingFlowModel.thuisFacts.contains { $0.localizedCaseInsensitiveContains("household") })

        flow.start()

        #expect(app.onboarding.status == .completed)
        #expect(app.boot.phase == .main)
        #expect(app.preferences.storedString(forKey: PreferenceKey.onboardingCompleted) == "true")
        #expect(telemetry.events.map(\.name) == ["onboarding_finished"])
        #expect(telemetry.events.first?.payload == ["outcome": .string("completed"), "step": .int(0)])
    }

    @Test("finishing twice completes and logs once")
    func finishesOnce() async throws {
        let (_, flow, telemetry) = try await accountOnboarding()

        flow.start()
        flow.start()

        #expect(telemetry.events.count == 1)
    }

    @Test("the container makes the flow over its own onboarding")
    func containerMakesTheFlow() async {
        let app = AppContainer.preview(seed: false, onboardingCompleted: false)
        await app.boot.run()
        app.makeOnboardingFlow().start()
        #expect(app.onboarding.status == .completed)
    }
}
