import CoreGraphics
import Foundation
@testable import LabelEditor
import Testing

/// `LabelGeometry` against render.md and the server's own tests (`backend/crates/render/src/geometry.rs`).
@Suite struct LabelEditorGeometryTests {
    let a4 = CGSize(width: 595, height: 842)

    @Test func actualSizeIsAHundredPercent() {
        let crop = LabelCrop(pageIndex: 0, rect: CGRect(x: 0, y: 0, width: 288, height: 432), rotation: .none)
        #expect(crop.scalePercent == 100)
        #expect(LabelRotation.quarter.aspect == 1.5)
        #expect(abs(LabelRotation.none.aspect - 2.0 / 3.0) < 1e-12)
    }

    @Test func fitOnPortraitA4IsUprightAndHeightBound() {
        let crop = LabelGeometry.fit(page: a4, pageIndex: 0)
        #expect(crop.rotation == .none)
        #expect(abs(crop.rect.height - 842) < 1e-9)
        #expect(abs(crop.rect.width - 842 / 1.5) < 1e-9)
        #expect(abs(crop.center.x - 297.5) < 1e-9 && abs(crop.center.y - 421) < 1e-9)
        #expect(!LabelGeometry.extendsBeyondPage(crop, page: a4))
        // 288 / 561.33: far below 90 %, so a PDF warns.
        #expect(LabelGeometry.warnings(for: crop, page: a4, isPicture: false) == [.smallerThanActualSize])
    }

    @Test func fitOnLandscapeIsSidewaysForThePageShape() {
        let landscape = CGSize(width: 842, height: 595)
        let crop = LabelGeometry.fit(page: landscape, pageIndex: 2)
        #expect(crop.rotation == .quarter)
        #expect(crop.pageIndex == 2)
        #expect(abs(crop.rect.width - 842) < 1e-9)
        #expect(abs(crop.rect.height - 842 / 1.5) < 1e-9)
        #expect(!LabelGeometry.extendsBeyondPage(crop, page: landscape))
        // The server's Crop::fit(A4, Clockwise90): width bound by the page's width.
        let sideways = LabelGeometry.fit(page: a4, pageIndex: 0, rotation: .quarter)
        #expect(abs(sideways.rect.width - 595) < 1e-9)
        #expect(!LabelGeometry.extendsBeyondPage(sideways, page: a4))
    }

    @Test func actualSizeIsCentredOnTheFrame() {
        // geometry.rs: Crop::actual_size(0, (200, 300), Upright) == Rect(56, 84, 288, 432).
        let around = LabelGeometry.centered(pageIndex: 0, center: CGPoint(x: 200, y: 300), shortSide: 500, rotation: .none)
        let crop = LabelGeometry.actualSize(around: around)
        #expect(crop.rect == CGRect(x: 56, y: 84, width: 288, height: 432))
        #expect(abs(crop.scalePercent - 100) < 1e-9)
        let turned = LabelGeometry.actualSize(page: CGSize(width: 600, height: 800), pageIndex: 1, rotation: .quarter)
        #expect(turned.rect == CGRect(x: 84, y: 256, width: 432, height: 288))
    }

    @Test func rotateKeepsCentreAndScale() {
        // geometry.rs: actual_size(1, (300, 400), Upright).rotated_clockwise() == Rect(84, 256, 432, 288).
        let crop = LabelGeometry.centered(pageIndex: 1, center: CGPoint(x: 300, y: 400), shortSide: 288, rotation: .none)
        let rotated = LabelGeometry.rotated(crop)
        #expect(rotated.rotation == .quarter)
        #expect(rotated.rect == CGRect(x: 84, y: 256, width: 432, height: 288))
        #expect(rotated.pageIndex == 1)
        // Four turns come back to the start.
        var again = crop
        for _ in 0..<4 { again = LabelGeometry.rotated(again) }
        #expect(again.isSame(as: crop))
        let scaled = LabelGeometry.centered(pageIndex: 0, center: CGPoint(x: 100, y: 100), shortSide: 200, rotation: .threeQuarters)
        #expect(LabelGeometry.rotated(scaled).rotation == .none)
        #expect(abs(LabelGeometry.rotated(scaled).scalePercent - scaled.scalePercent) < 1e-9)
    }

    @Test func shortSideIsClamped() {
        let tiny = LabelGeometry.centered(pageIndex: 0, center: .zero, shortSide: 3, rotation: .none)
        #expect(tiny.shortSide == 36)
        #expect(abs(tiny.scalePercent - 800) < 1e-9)
        let huge = LabelGeometry.centered(pageIndex: 0, center: .zero, shortSide: 99_999, rotation: .half)
        #expect(huge.shortSide == 2880)
        #expect(abs(huge.scalePercent - 10) < 1e-9)
        let broken = LabelGeometry.centered(pageIndex: 0, center: CGPoint(x: CGFloat.nan, y: 1), shortSide: .infinity, rotation: .none)
        #expect(broken.shortSide == 288)
        #expect(broken.center == .zero)
        let frame = LabelGeometry.actualSize(page: a4, pageIndex: 0, rotation: .none)
        #expect(LabelGeometry.scaled(frame, by: 1000, page: a4).shortSide == 2880)
        #expect(LabelGeometry.scaled(frame, by: 0.001, page: a4).shortSide == 36)
        #expect(LabelGeometry.scaled(frame, by: .nan, page: a4).isSame(as: frame))
    }

    @Test func movingKeepsTheFrameOnThePage() {
        let frame = LabelGeometry.actualSize(page: a4, pageIndex: 0, rotation: .none)
        let moved = LabelGeometry.moved(frame, by: CGSize(width: 10, height: -20), page: a4)
        #expect(moved.center == CGPoint(x: frame.center.x + 10, y: frame.center.y - 20))
        // Far away: the centre stops at the page's edge, so the frame still overlaps the page.
        let away = LabelGeometry.moved(frame, by: CGSize(width: -5000, height: 5000), page: a4)
        #expect(away.center == CGPoint(x: 0, y: 842))
        #expect(LabelGeometry.overlapsPage(away, page: a4))
        #expect(LabelGeometry.extendsBeyondPage(away, page: a4))
        #expect(away.shortSide == frame.shortSide)
    }

    @Test func scaleFromPercentKeepsTheCentre() {
        let frame = LabelGeometry.actualSize(page: a4, pageIndex: 0, rotation: .none)
        let smaller = LabelGeometry.withScalePercent(frame, 87.5)
        #expect(abs(smaller.scalePercent - 87.5) < 1e-9)
        #expect(smaller.center == frame.center)
    }

    @Test func picturesAre203DotsPerInch() {
        // geometry.rs: a 600 x 900 px image fitted has 600 source pixels across 4 in.
        let image = LabelGeometry.imagePageSize(widthPixels: 600, heightPixels: 900)
        #expect(abs(image.width - 600 * 72 / 203) < 1e-9)
        let fitted = LabelGeometry.fit(page: image, pageIndex: 0)
        #expect(abs(LabelGeometry.sourcePixelsAcrossShortSide(fitted) - 600) < 1e-9)
        #expect(LabelGeometry.warnings(for: fitted, page: image, isPicture: true) == [.lowResolution])
        // 812 pixels across fill the label's 812 dots: no warning.
        let sharp = LabelGeometry.imagePageSize(widthPixels: 812, heightPixels: 1218)
        #expect(LabelGeometry.warnings(for: LabelGeometry.fit(page: sharp, pageIndex: 0), page: sharp, isPicture: true).isEmpty)
        // A picture never gets the PDF's size warning.
        #expect(!LabelGeometry.warnings(for: fitted, page: image, isPicture: true).contains(.smallerThanActualSize))
    }

    @Test func warningsFollowScaleAndPage() {
        // geometry.rs: actual size centred on A4 warns about nothing; at (0, 0) it sticks out.
        let actual = LabelGeometry.centered(pageIndex: 0, center: CGPoint(x: 297.5, y: 421), shortSide: 288, rotation: .none)
        #expect(LabelGeometry.warnings(for: actual, page: a4, isPicture: false).isEmpty)
        let corner = LabelGeometry.centered(pageIndex: 0, center: .zero, shortSide: 288, rotation: .none)
        #expect(LabelGeometry.warnings(for: corner, page: a4, isPicture: false) == [.extendsBeyondPage])
        // 0.5 pt of tolerance, as the server.
        let edge = LabelCrop(pageIndex: 0, rect: CGRect(x: -0.4, y: 0, width: 288, height: 432), rotation: .none)
        #expect(!LabelGeometry.extendsBeyondPage(edge, page: a4))
        let away = LabelGeometry.centered(pageIndex: 0, center: CGPoint(x: -1000, y: -1000), shortSide: 288, rotation: .none)
        #expect(!LabelGeometry.overlapsPage(away, page: a4))
        // 89.9 % warns, 90 % does not.
        #expect(LabelGeometry.warnings(for: LabelGeometry.withScalePercent(actual, 89.9), page: a4, isPicture: false) == [.smallerThanActualSize])
        #expect(LabelGeometry.warnings(for: LabelGeometry.withScalePercent(actual, 90), page: a4, isPicture: false).isEmpty)
    }

    @Test func serverShapesRoundTrip() throws {
        let label = try LabelEditorFixtures.label("returns_label_create.created")
        let crop = LabelCrop(label.crop)
        #expect(crop.pageIndex == 1)
        #expect(crop.rotation == .quarter)
        #expect(abs(crop.scalePercent - label.crop.scalePercent) < 1e-9)
        let input = crop.input
        #expect(input.pageIndex == 1 && input.rotation == 90)
        #expect(input.rect.x == label.crop.rect.x && input.rect.height == label.crop.rect.height)
        #expect(LabelRotation(degrees: 45) == nil)
    }
}
