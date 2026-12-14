import FeatureReturns
import Testing

@Suite struct FeatureReturnsSkeletonTests {
    @Test func reasonsAreModulePrefixed() {
        #expect(ReturnsReasons.all.allSatisfy { $0.hasPrefix("returns.") })
    }
}
