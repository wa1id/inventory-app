import AppCore
import CoreGraphics
import Foundation
import InventoryStrings
import Observation
import ThuisAPI

/// The crop editor's state (label-editor.md, "The editor"): the label, its current page, the frame
/// being edited, its warnings, Fit, Actual size, Rotate, pages, the "Remember" switch, and Next,
/// which saves the frame with `If-Match` and remembers it for labels like this one when asked.
/// Geometry stays in crop space; views convert at the edge.
@MainActor
@Observable
public final class LabelEditorModel {
    public enum Phase: Equatable, Sendable {
        case loading
        case ready
        /// The label could not be loaded: the text, and Try again.
        case failed(String)
    }

    public let labelID: String
    public private(set) var phase: Phase
    /// The label as the server last sent it.
    public private(set) var label: Components.Schemas.ReturnsLabel?
    /// The return it belongs to (title, actions).
    public private(set) var caseInfo: LabelCaseInfo?
    /// The frame being edited (what Next saves).
    public private(set) var crop: LabelCrop
    /// The frame the server has.
    public private(set) var savedCrop: LabelCrop?
    /// The "Remember this position for labels like this one" switch.
    public var remembers = false
    /// A line under the buttons after Fit: what it snapped to, or that it could not look.
    public private(set) var hint: String?
    /// A refusal, or that someone else changed the label meanwhile; cleared by the next action.
    public private(set) var message: String?
    public private(set) var isSaving = false
    public private(set) var isFitting = false

    @ObservationIgnored let api: LabelEditorAPI
    @ObservationIgnored let texts: ProblemTexts
    @ObservationIgnored let previews: LabelPagePreviews
    /// The label's version and position when the editor opened (or last remembered): whether
    /// this session moved the frame, and whether it opened at a saved position.
    @ObservationIgnored private var openedVersion: Int32?
    @ObservationIgnored private var openedAtSavedPosition = false
    /// Counts the person's edits: an answer to Fit that arrives after a newer edit is dropped.
    @ObservationIgnored private var edits = 0

    /// An editor for `labelID`. Give `label` and `caseInfo` when the caller has them (an import
    /// just made them); otherwise ``load()`` fetches both.
    public init(
        labelID: String,
        api: LabelEditorAPI,
        texts: ProblemTexts,
        previews: LabelPagePreviews,
        label: Components.Schemas.ReturnsLabel? = nil,
        caseInfo: LabelCaseInfo? = nil
    ) {
        self.labelID = labelID
        self.api = api
        self.texts = texts
        self.previews = previews
        self.caseInfo = caseInfo
        self.crop = label.map { LabelCrop($0.crop) } ?? LabelCrop(pageIndex: 0, rect: .zero, rotation: .none)
        self.phase = .loading
        self.label = label
        if let label, caseInfo != nil { opened(label) }
    }

    // MARK: Loading

    /// Fetches the label (and its return when not given). Safe to call again after a failure.
    public func load() async {
        if phase == .ready { return }
        phase = .loading
        do throws(LabelEditorFailure) {
            let label: Components.Schemas.ReturnsLabel
            if let known = self.label { label = known } else { label = try await api.label(labelID) }
            if caseInfo == nil { caseInfo = try await api.caseInfo(label.caseId) }
            opened(label)
        } catch {
            phase = .failed(error.text(texts))
        }
    }

    private func opened(_ label: Components.Schemas.ReturnsLabel) {
        self.label = label
        let saved = LabelCrop(label.crop)
        savedCrop = saved
        crop = saved
        openedVersion = label.version
        openedAtSavedPosition = label.atSavedPosition
        // On for the first position of a layout, and for a label that opened at its saved
        // position (it only saves when the frame moves); a one-off frame where a position is
        // saved stays off unless the person asks (as the console's editor).
        remembers = !label.hasSavedPosition || label.atSavedPosition
        phase = .ready
    }

    // MARK: What the view shows

    /// The label's pages in order.
    public var pages: [Components.Schemas.ReturnsPage] {
        (label?.pages ?? []).sorted { $0.index < $1.index }
    }

    /// The page the frame is on.
    public var page: Components.Schemas.ReturnsPage? {
        pages.first { Int($0.index) == crop.pageIndex }
    }

    /// The current page's size in crop space.
    public var pageSize: CGSize { size(ofPage: crop.pageIndex) }

    public func size(ofPage index: Int) -> CGSize {
        guard let page = pages.first(where: { Int($0.index) == index }) else { return .zero }
        return CGSize(width: page.width, height: page.height)
    }

    /// A picture (PNG, JPEG) rather than a PDF: its warning is about blur, not size.
    public var isPicture: Bool { label?.mediaType.hasPrefix("image/") ?? false }

    /// The frame differs from the server's.
    public var isDirty: Bool {
        guard let savedCrop else { return false }
        return !crop.isSame(as: savedCrop)
    }

    /// The scale shown, rounded ("Print size 96 %").
    public var scalePercent: Int { Int(crop.scalePercent.rounded()) }

    /// What the editor warns about now: the frame's own warnings (scale, outside the page), and
    /// the server's `blank` while the frame is the saved one (only the server can tell).
    public var warnings: [LabelWarning] {
        guard label != nil, pageSize != .zero else { return [] }
        var warnings = LabelGeometry.warnings(for: crop, page: pageSize, isPicture: isPicture)
        if !isDirty, label?.warnings.contains(where: { $0.kind == .blank }) == true { warnings.append(.blank) }
        return warnings
    }

    /// The scale itself is a warning (shown in orange).
    public var scaleWarns: Bool {
        warnings.contains(.smallerThanActualSize) || warnings.contains(.lowResolution)
    }

    /// Whether the switch shows: some page of the label has text. A picture never matches a
    /// saved position, so offering the switch would mislead.
    public var canRemember: Bool {
        label?.pages.contains { $0.hasText } ?? false
    }

    /// The switch's title: "Remember this position for labels like this one", or "Replace the
    /// saved position for labels like this one" when one is saved. Nil when there is no switch.
    public var rememberTitle: String? {
        guard canRemember, let label else { return nil }
        return label.hasSavedPosition ? L10n.LabelEditor.Remember.replace : L10n.LabelEditor.Remember.on
    }

    /// The line under the switch; nil when there is no switch.
    public var rememberHint: String? {
        guard canRemember, let label else { return nil }
        if label.hasSavedPosition {
            return "\(L10n.LabelEditor.Remember.saved) \(L10n.LabelEditor.Remember.hint)"
        }
        return L10n.LabelEditor.Remember.hint
    }

    /// The text of a warning.
    public static func text(for warning: LabelWarning) -> String {
        switch warning {
        case .smallerThanActualSize: L10n.LabelEditor.Warnings.smaller
        case .lowResolution: L10n.LabelEditor.Warnings.lowResolution
        case .extendsBeyondPage: L10n.LabelEditor.Warnings.extendsBeyondPage
        case .blank: L10n.LabelEditor.Warnings.blank
        }
    }

    /// The picture of a page, at most `pixels` on its long side.
    public func pagePicture(pageIndex: Int, pixels: Int) async throws(LabelEditorFailure) -> Data {
        try await previews.page(api, labelID: labelID, pageIndex: pageIndex, pixels: pixels)
    }

    // MARK: Editing

    /// The person moved or resized the frame (a gesture's new frame, computed from where it
    /// started with ``LabelGeometry``). Clamped as the server would.
    public func update(_ new: LabelCrop) {
        guard new.pageIndex == crop.pageIndex else { return }
        edited(LabelGeometry.centered(pageIndex: new.pageIndex, center: new.center, shortSide: new.shortSide, rotation: new.rotation))
    }

    /// Moves the frame by `delta` crop-space points (VoiceOver's actions, the keyboard).
    public func move(by delta: CGSize) {
        edited(LabelGeometry.moved(crop, by: delta, page: pageSize))
    }

    /// Grows (`factor` > 1) or shrinks the frame about its centre.
    public func scale(by factor: CGFloat) {
        edited(LabelGeometry.scaled(crop, by: factor, page: pageSize))
    }

    /// Actual size: 100 %, centred on the frame.
    public func actualSize() {
        edited(LabelGeometry.actualSize(around: crop))
    }

    /// Rotate: a quarter turn clockwise about the frame's centre, same scale.
    public func rotate() {
        edited(LabelGeometry.rotated(crop))
    }

    private func edited(_ new: LabelCrop) {
        edits += 1
        crop = new
        hint = nil
        message = nil
    }

    /// Fit: the label the server found on this page, frame and turn: the page's `suggested`, else
    /// the suggestion request (kept for the page), else, only when that fails, the largest frame
    /// inside the page with "Couldn't look at this page. The frame fills it."
    public func fit() async {
        guard let page else { return }
        let index = crop.pageIndex
        edits += 1
        let edit = edits
        message = nil
        if let suggested = page.suggested {
            crop = LabelCrop(suggested, pageIndex: index)
            hint = Self.hint(for: suggested.reason)
            return
        }
        isFitting = true
        defer { isFitting = false }
        do throws(LabelEditorFailure) {
            let suggestion = try await previews.suggestion(api, labelID: labelID, pageIndex: index)
            guard edit == edits else { return }
            crop = LabelCrop(suggestion, pageIndex: index)
            hint = Self.hint(for: suggestion.reason)
        } catch {
            guard edit == edits else { return }
            crop = LabelGeometry.fit(page: size(ofPage: index), pageIndex: index)
            hint = L10n.LabelEditor.Editor.fitFallback
        }
    }

    /// Puts the frame on another page and fits it there (as Fit).
    public func selectPage(_ index: Int) async {
        guard index != crop.pageIndex, pages.contains(where: { Int($0.index) == index }) else { return }
        edits += 1
        // Where the frame is until Fit answers: the page's largest frame.
        crop = LabelGeometry.fit(page: size(ofPage: index), pageIndex: index)
        hint = nil
        await fit()
    }

    static func hint(for reason: Components.Schemas.ReturnsSuggestionReason) -> String {
        switch reason {
        case .labelOutline: L10n.LabelEditor.Editor.FitReason.labelOutline
        case .contentBounds: L10n.LabelEditor.Editor.FitReason.contentBounds
        case .wholePage: L10n.LabelEditor.Editor.FitReason.wholePage
        }
    }

    // MARK: Next

    /// Next: saves a changed frame (`If-Match`; on 412 the label is reloaded and the person's frame
    /// stays for them to save again), then, with the switch shown and on, remembers the position
    /// unless the frame did not move and the label opened at its saved position. True when
    /// everything is saved and the preview may show.
    public func save() async -> Bool {
        guard var current = label, !isSaving else { return false }
        isSaving = true
        defer { isSaving = false }
        message = nil
        if isDirty {
            do throws(LabelEditorFailure) {
                current = try await api.setCrop(crop, labelID: labelID, version: current.version)
            } catch {
                if case .problem(let problem) = error, problem.code == .preconditionFailed {
                    await reloadKeepingFrame()
                    message = L10n.LabelEditor.Editor.changedElsewhere
                } else {
                    message = error.text(texts)
                }
                return false
            }
            label = current
            let saved = LabelCrop(current.crop)
            savedCrop = saved
            crop = saved
        }
        let moved = current.version != openedVersion
        if remembers, canRemember, moved || !openedAtSavedPosition {
            do throws(LabelEditorFailure) {
                try await api.rememberPosition(labelID: labelID)
            } catch {
                message = error.text(texts)
                return false
            }
            // The label now sits at its saved position: a later Next without a change saves nothing.
            if let fresh = try? await api.label(labelID) { label = fresh }
            openedVersion = label?.version
            openedAtSavedPosition = true
        }
        return true
    }

    /// After a 412: the server's label (its new version), with the person's frame kept on top.
    private func reloadKeepingFrame() async {
        guard let fresh = try? await api.label(labelID) else { return }
        label = fresh
        savedCrop = LabelCrop(fresh.crop)
    }
}
