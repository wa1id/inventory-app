import AppCore
import CoreGraphics
import Foundation
import HTTPTypes
import InventoryStrings
@testable import LabelEditor
import Testing
import ThuisAPI

/// The editor's model (label-editor.md, "The editor"): Fit, Actual size, Rotate, pages, warnings,
/// the "Remember" switch, and Next with `If-Match`, against recorded answers.
@MainActor
@Suite struct LabelEditorModelTests {
    func editor(_ fixture: String, transport: LabelEditorReplayTransport, edit: (inout Components.Schemas.ReturnsLabel) -> Void = { _ in }) throws -> LabelEditorModel {
        let detail = try LabelEditorFixtures.detail(fixture)
        var label = try #require(detail.label)
        edit(&label)
        return LabelEditorModel(
            labelID: label.id,
            api: LabelEditorFixtures.api(transport),
            texts: LabelEditorFixtures.texts(),
            previews: LabelPagePreviews(),
            label: label,
            caseInfo: LabelCaseInfo(detail._case)
        )
    }

    // MARK: Fit

    @Test func fitUsesThePagesSuggestionFirst() async throws {
        let transport = LabelEditorReplayTransport()
        let model = try editor("returns_case_import.created", transport: transport)
        #expect(model.phase == .ready)
        let suggested = try #require(model.page?.suggested)
        model.actualSize()
        model.move(by: CGSize(width: 40, height: 40))
        #expect(model.isDirty)
        await model.fit()
        #expect(model.crop == LabelCrop(suggested, pageIndex: 0))
        #expect(model.hint == L10n.LabelEditor.Editor.FitReason.labelOutline)
        #expect(transport.sent.isEmpty)
        #expect(!model.isDirty)
    }

    @Test func fitAsksTheServerWhenThePageHasNone() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_page_suggestion", with: try .fixture("returns_label_page_suggestion.from_template"))
        // A label a saved position placed: no `suggested` on its page.
        let model = try editor("returns_case_import.from_template", transport: transport)
        #expect(model.page?.suggested == nil)
        await model.fit()
        let suggestion = try LabelEditorFixtures.decode(Components.Schemas.ReturnsPageSuggestion.self, "returns_label_page_suggestion.from_template")
        // Frame and turn taken as they are.
        #expect(model.crop.rect == CGRect(suggestion.rect))
        #expect(model.crop.rotation.rawValue == Int(suggestion.rotation))
        #expect(model.hint == L10n.LabelEditor.Editor.FitReason.labelOutline)
        let asked = try #require(transport.sent("returns_label_page_suggestion").first)
        #expect(asked.request.path == "/api/v1/returns/labels/\(model.labelID)/pages/0/suggestion")
        // Kept for the page: a second Fit asks nothing.
        model.rotate()
        await model.fit()
        #expect(transport.sent("returns_label_page_suggestion").count == 1)
        #expect(model.crop.rotation.rawValue == Int(suggestion.rotation))
    }

    @Test func fitFallsBackOnlyWhenTheRequestFails() async throws {
        for answer in [LabelEditorAnswer.offline, try .fixture("returns_case_import.file_type", status: .serviceUnavailable)] {
            let transport = LabelEditorReplayTransport()
            transport.answer("returns_label_page_suggestion", with: answer)
            let model = try editor("returns_case_import.from_template", transport: transport)
            model.rotate()
            await model.fit()
            #expect(model.crop == LabelGeometry.fit(page: model.pageSize, pageIndex: 0))
            #expect(model.crop.rotation == .none)
            #expect(model.hint == L10n.LabelEditor.Editor.fitFallback)
        }
    }

    @Test func choosingAPageFitsOnItFrameAndTurn() async throws {
        let transport = LabelEditorReplayTransport()
        let label = try LabelEditorFixtures.label("returns_label_create.created")
        let model = LabelEditorModel(labelID: label.id, api: LabelEditorFixtures.api(transport), texts: LabelEditorFixtures.texts(), previews: LabelPagePreviews(), label: label, caseInfo: LabelCaseInfo(id: label.caseId, title: "Zalando", actions: [.edit, .print]))
        #expect(model.pages.count == 2)
        #expect(model.crop.pageIndex == 1)
        await model.selectPage(0)
        let suggested = try #require(label.pages[0].suggested)
        #expect(model.crop == LabelCrop(suggested, pageIndex: 0))
        #expect(model.crop.rotation == .quarter)
        #expect(model.hint == L10n.LabelEditor.Editor.FitReason.contentBounds)
        await model.selectPage(7)
        #expect(model.crop.pageIndex == 0)
    }

    // MARK: Buttons and gestures

    @Test func actualSizeAndRotateWorkOnTheFrame() throws {
        let model = try editor("returns_case_import.created", transport: LabelEditorReplayTransport())
        let center = model.crop.center
        model.actualSize()
        #expect(model.scalePercent == 100)
        #expect(abs(model.crop.center.x - center.x) < 1e-9 && abs(model.crop.center.y - center.y) < 1e-9)
        model.rotate()
        #expect(model.crop.rotation == .quarter)
        #expect(model.crop.rect.size == CGSize(width: 432, height: 288))
        model.scale(by: 2)
        #expect(model.scalePercent == 50)
        model.update(LabelGeometry.centered(pageIndex: 0, center: CGPoint(x: 100, y: 100), shortSide: 10, rotation: .quarter))
        #expect(model.crop.shortSide == 36)
        // A frame for another page is not this editor's.
        model.update(LabelGeometry.centered(pageIndex: 3, center: .zero, shortSide: 288, rotation: .none))
        #expect(model.crop.pageIndex == 0)
    }

    @Test func warningsFollowTheFrame() throws {
        let pdf = try editor("returns_case_import.created", transport: LabelEditorReplayTransport())
        #expect(pdf.warnings.isEmpty)
        #expect(pdf.scalePercent == 96)
        pdf.update(LabelGeometry.centered(pageIndex: 0, center: CGPoint(x: pdf.pageSize.width / 2, y: pdf.pageSize.height / 2), shortSide: 345.6, rotation: .none))
        #expect(pdf.warnings == [.smallerThanActualSize])
        #expect(pdf.scaleWarns)
        pdf.move(by: CGSize(width: -400, height: 0))
        #expect(pdf.warnings.contains(.extendsBeyondPage))

        let picture = try editor("returns_case_import.picture", transport: LabelEditorReplayTransport())
        #expect(picture.isPicture)
        #expect(picture.warnings == [.lowResolution])
        #expect(picture.scaleWarns)

        // `blank` only the server can tell, and only for the frame it rendered.
        let blank = try editor("returns_case_import.created", transport: LabelEditorReplayTransport()) { label in
            label.warnings = [.init(kind: .blank)]
        }
        #expect(blank.warnings == [.blank])
        blank.move(by: CGSize(width: 5, height: 0))
        #expect(!blank.warnings.contains(.blank))
    }

    // MARK: Remember

    /// On when nothing is saved for this layout yet or the label opened at the saved position; off
    /// for a one-off label whose layout has one (the console's rule).
    @Test(arguments: [(false, false, true), (false, true, true), (true, true, true), (true, false, false)])
    func rememberDefault(hasSavedPosition: Bool, atSavedPosition: Bool, on: Bool) throws {
        let model = try editor("returns_case_import.created", transport: LabelEditorReplayTransport()) { label in
            label.hasSavedPosition = hasSavedPosition
            label.atSavedPosition = atSavedPosition
        }
        #expect(model.canRemember)
        #expect(model.remembers == on)
        #expect(model.rememberTitle == (hasSavedPosition ? L10n.LabelEditor.Remember.replace : L10n.LabelEditor.Remember.on))
        #expect(model.rememberHint == (hasSavedPosition ? "\(L10n.LabelEditor.Remember.saved) \(L10n.LabelEditor.Remember.hint)" : L10n.LabelEditor.Remember.hint))
    }

    @Test func theWordsAreThePlainOnes() {
        #expect(L10n.LabelEditor.Remember.on == "Remember this position for labels like this one")
        #expect(L10n.LabelEditor.Remember.replace == "Replace the saved position for labels like this one")
        #expect(L10n.LabelEditor.Remember.hint == "The next label with the same layout opens here.")
        #expect(L10n.LabelEditor.Remember.saved == "A position is saved for labels like this one.")
    }

    @Test func withoutTextOnAnyPageThereIsNoSwitch() async throws {
        // A picture label: no page has text, so it never matches a saved position.
        let transport = LabelEditorReplayTransport()
        let model = try editor("returns_case_import.picture", transport: transport)
        #expect(model.label?.pages.allSatisfy { !$0.hasText } == true)
        #expect(!model.canRemember)
        #expect(model.rememberTitle == nil)
        #expect(model.rememberHint == nil)
        #expect(model.remembers, "the default follows the rule; without the switch it is never used")
        #expect(await model.save())
        #expect(transport.sent("returns_template_create").isEmpty)

        // The same for a PDF whose pages carry no text.
        let scanned = LabelEditorReplayTransport()
        let pdf = try editor("returns_case_import.created", transport: scanned) { label in
            for index in label.pages.indices { label.pages[index].hasText = false }
        }
        #expect(pdf.rememberTitle == nil)
        #expect(await pdf.save())
        #expect(scanned.sent("returns_template_create").isEmpty)
    }

    // MARK: Next

    @Test func nextSavesAChangedFrameWithIfMatch() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_crop_set", with: try .fixture("returns_label_crop_set.ok", etag: "\"2\""))
        transport.answer("returns_template_create", with: try .fixture("returns_template_create.created", status: .created, etag: "\"1\""))
        transport.answer("returns_label_get", with: try .fixture("returns_label_crop_set.ok", etag: "\"2\""))
        let model = try editor("returns_case_import.created", transport: transport)
        model.actualSize()
        let frame = model.crop
        #expect(await model.save())
        let put = try #require(transport.sent("returns_label_crop_set").first)
        #expect(put.request.headerFields[.ifMatch] == "\"1\"")
        let body = try #require(put.body)
        let sent = try JSONDecoder().decode(Components.Schemas.ReturnsCropInput.self, from: body)
        #expect(sent == frame.input)
        #expect(model.label?.version == 2)
        #expect(!model.isDirty)
        // On by default (nothing saved for this layout yet): remembered, {label_id} and nothing else.
        let template = try #require(transport.sent("returns_template_create").first)
        let templateBody = try #require(template.body)
        let input = try JSONDecoder().decode(Components.Schemas.ReturnsTemplateCreate.self, from: templateBody)
        #expect(input == Components.Schemas.ReturnsTemplateCreate(labelId: model.labelID))
        let json = try JSONSerialization.jsonObject(with: templateBody) as? [String: Any]
        #expect(json.map { Set($0.keys) } == ["label_id"])
        // Next again without a change saves nothing.
        #expect(await model.save())
        #expect(transport.sent("returns_label_crop_set").count == 1)
        #expect(transport.sent("returns_template_create").count == 1)
    }

    @Test func anUnmovedFrameIsRememberedUnlessItOpenedAtTheSavedPosition() async throws {
        // Opened at a suggestion (nothing saved yet): Next remembers it even unmoved.
        let fresh = LabelEditorReplayTransport()
        fresh.answer("returns_template_create", with: try .fixture("returns_template_create.created", status: .created))
        let suggested = try editor("returns_case_import.created", transport: fresh)
        #expect(await suggested.save())
        #expect(fresh.sent("returns_label_crop_set").isEmpty)
        #expect(fresh.sent("returns_template_create").count == 1)

        // Opened at the saved position, not moved: nothing to save.
        let placed = LabelEditorReplayTransport()
        let atSaved = try editor("returns_case_import.from_template", transport: placed)
        #expect(atSaved.label?.atSavedPosition == true)
        #expect(atSaved.remembers)
        #expect(atSaved.rememberTitle == L10n.LabelEditor.Remember.replace)
        #expect(await atSaved.save())
        #expect(placed.sent.isEmpty)

        // The same, moved: saved and remembered again.
        let moved = LabelEditorReplayTransport()
        moved.answer("returns_label_crop_set", with: try .fixture("returns_label_crop_set.ok"))
        moved.answer("returns_template_create", with: try .fixture("returns_template_create.created", status: .created))
        let again = try editor("returns_case_import.from_template", transport: moved)
        again.move(by: CGSize(width: 12, height: 0))
        #expect(await again.save())
        #expect(moved.sent("returns_label_crop_set").count == 1)
        #expect(moved.sent("returns_template_create").count == 1)

        // Switched off: saved, not remembered.
        let off = LabelEditorReplayTransport()
        off.answer("returns_label_crop_set", with: try .fixture("returns_label_crop_set.ok"))
        let one = try editor("returns_case_import.created", transport: off)
        one.remembers = false
        one.actualSize()
        #expect(await one.save())
        #expect(off.sent("returns_label_crop_set").count == 1)
        #expect(off.sent("returns_template_create").isEmpty)

        // A one-off label whose layout has a saved position elsewhere: off by default, so moving it
        // saves the frame and leaves the saved position alone.
        let oneOff = LabelEditorReplayTransport()
        oneOff.answer("returns_label_crop_set", with: try .fixture("returns_label_crop_set.ok"))
        let other = try editor("returns_case_import.created", transport: oneOff) { label in
            label.hasSavedPosition = true
            label.atSavedPosition = false
        }
        #expect(!other.remembers)
        other.actualSize()
        #expect(await other.save())
        #expect(oneOff.sent("returns_label_crop_set").count == 1)
        #expect(oneOff.sent("returns_template_create").isEmpty)
    }

    @Test func a412ReloadsAndKeepsThePersonsFrame() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_crop_set", with: try .fixture("returns_label_crop_set.precondition_failed", status: .preconditionFailed), try .fixture("returns_label_crop_set.ok"))
        // Someone else saved version 2 meanwhile.
        transport.answer("returns_label_get", with: try .fixture("returns_label_crop_set.ok", etag: "\"2\""))
        transport.answer("returns_template_create", with: try .fixture("returns_template_create.created", status: .created))
        let model = try editor("returns_case_import.created", transport: transport)
        model.actualSize()
        model.move(by: CGSize(width: 3, height: 7))
        let mine = model.crop
        #expect(await model.save() == false)
        #expect(model.message == L10n.LabelEditor.Editor.changedElsewhere)
        #expect(model.crop == mine)
        #expect(model.label?.version == 2)
        #expect(model.isDirty)
        // Saving again uses the new version.
        #expect(await model.save())
        let puts = transport.sent("returns_label_crop_set")
        #expect(puts.map { $0.request.headerFields[.ifMatch] } == ["\"1\"", "\"2\""])
    }

    @Test func aRefusedFrameIsTold() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_crop_set", with: try .fixture("returns_label_crop_set.frame_invalid", status: .unprocessableContent))
        let model = try editor("returns_case_import.created", transport: transport)
        model.actualSize()
        #expect(await model.save() == false)
        #expect(model.message == L10n.LabelEditor.Problems.frameInvalid)
        #expect(transport.sent("returns_template_create").isEmpty)
        // The next edit clears it.
        model.rotate()
        #expect(model.message == nil)
    }

    @Test func aFailedTemplateKeepsTheSavedFrame() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_template_create", with: .offline)
        let model = try editor("returns_case_import.created", transport: transport)
        #expect(await model.save() == false)
        #expect(model.message == LabelEditorProblems.offlineText)
        transport.answer("returns_template_create", with: try .fixture("returns_template_create.created", status: .created))
        transport.answer("returns_label_get", with: try .fixture("returns_label_get.ok"))
        #expect(await model.save())
        #expect(transport.sent("returns_template_create").count == 2)
    }

    // MARK: Loading

    @Test func loadFetchesTheLabelAndItsReturn() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_get", with: .offline, try .fixture("returns_label_get.ok", etag: "\"1\""))
        transport.answer("returns_case_get", with: try .fixture("returns_case_get.ok", etag: "\"2\""))
        let label = try LabelEditorFixtures.label("returns_label_get.ok")
        let model = LabelEditorModel(labelID: label.id, api: LabelEditorFixtures.api(transport), texts: LabelEditorFixtures.texts(), previews: LabelPagePreviews())
        #expect(model.phase == .loading)
        await model.load()
        #expect(model.phase == .failed(LabelEditorProblems.offlineText))
        await model.load()
        #expect(model.phase == .ready)
        #expect(model.caseInfo?.title == "Zalando")
        #expect(model.caseInfo?.actions == [.edit, .print])
        #expect(model.crop == LabelCrop(label.crop))
        #expect(model.remembers)
    }

    @Test func pagePicturesAreKept() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_page_preview", with: try .png("returns_label_page_preview.ok"))
        let model = try editor("returns_case_import.created", transport: transport)
        let first = try await model.pagePicture(pageIndex: 0, pixels: 256)
        let smaller = try await model.pagePicture(pageIndex: 0, pixels: 200)
        #expect(first == smaller)
        #expect(transport.sent("returns_label_page_preview").count == 1)
        #expect(transport.sent("returns_label_page_preview").first?.request.path?.contains("max_px=256") == true)
        #expect(LabelPagePreviews.pixels(forLongSide: 700, scale: 3) == 2048)
        #expect(LabelPagePreviews.pixels(forLongSide: 300, scale: 2) == 768)
        #expect(LabelPagePreviews.pixels(forLongSide: 10, scale: 1) == 256)
    }
}

/// The client sends versions as the server reads them: `If-Match: "1"`, never URI-encoded.
@Suite struct LabelEditorWireTests {
    @Test func ifMatchGoesOutQuoted() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_crop_set", with: try .fixture("returns_label_crop_set.ok"))
        let label = try LabelEditorFixtures.label("returns_label_get.ok")
        _ = try await LabelEditorFixtures.api(transport).setCrop(LabelCrop(label.crop), labelID: label.id, version: 1)
        let put = try #require(transport.sent("returns_label_crop_set").first)
        #expect(put.request.headerFields[.ifMatch] == "\"1\"")
        #expect(put.request.headerFields[.contentType] == "application/json; charset=utf-8")
    }
}
