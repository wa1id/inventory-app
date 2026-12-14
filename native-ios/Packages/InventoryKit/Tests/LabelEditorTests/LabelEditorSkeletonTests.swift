import CoreGraphics
import LabelEditor
import Testing

@Suite struct LabelEditorSkeletonTests {
    @Test func actualSizeIsAHundredPercent() {
        let crop = LabelCrop(pageIndex: 0, rect: CGRect(x: 0, y: 0, width: 288, height: 432), rotation: .none)
        #expect(crop.scalePercent == 100)
        #expect(LabelRotation.quarter.aspect == 1.5)
    }
}
