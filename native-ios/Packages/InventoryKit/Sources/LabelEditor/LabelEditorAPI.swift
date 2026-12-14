import AppCore
import Foundation
import OpenAPIRuntime
import ThuisAPI

/// Why a request of the label editor did not succeed: a refusal the server explained, or no
/// answer at all (offline, timed out).
public enum LabelEditorFailure: Error, Sendable, Hashable {
    case problem(ThuisProblem)
    case offline

    /// What the person reads: the registry's text for a refusal, "Needs internet" for no answer.
    @MainActor
    public func text(_ texts: ProblemTexts) -> String {
        switch self {
        case .problem(let problem): texts.text(for: problem)
        case .offline: LabelEditorProblems.offlineText
        }
    }

    /// The refusal's reason, nil when offline.
    public var reason: String? {
        if case .problem(let problem) = self { problem.reason } else { nil }
    }
}

/// A new return or a new label as the server made it from an uploaded file.
public struct LabelImportResult: Sendable, Hashable {
    /// The return (`ReturnsCase`): its id, title, shop and `actions`.
    public var caseInfo: LabelCaseInfo
    /// The label the server made, with its crop already chosen.
    public var label: Components.Schemas.ReturnsLabel?
    /// The same file was imported before: this is that return (`already_imported`).
    public var alreadyImported: Bool
}

/// What the editor and the print step need of the return a label belongs to.
public struct LabelCaseInfo: Sendable, Hashable {
    public var id: String
    public var title: String
    /// The shop's name, nil when the return has none (no "Remember" switch then).
    public var shopName: String?
    /// The server's list of what the person may do now (`print` among them or not).
    public var actions: [Components.Schemas.ReturnsAction]

    public init(id: String, title: String, shopName: String?, actions: [Components.Schemas.ReturnsAction]) {
        self.id = id
        self.title = title
        self.shopName = shopName
        self.actions = actions
    }

    public init(_ value: Components.Schemas.ReturnsCase) {
        self.init(id: value.id, title: value.title, shopName: value.shop?.name, actions: value.actions)
    }

    /// The flow offers Print (label-editor.md, "Print step").
    public var mayPrint: Bool { actions.contains(.print) }
}

/// The label editor's requests (backend returns.md: import, labels, suggestions, templates), each
/// turning the generated output into its value or a ``LabelEditorFailure``.
public struct LabelEditorAPI: Sendable {
    public let client: Client

    public init(client: Client) {
        self.client = client
    }

    /// `returns_case_import`: a new return from the file (201), or the return the same file made
    /// before (200, `already_imported`).
    public func importCase(_ upload: LabelUpload, spaceID: String, title: String? = nil) async throws(LabelEditorFailure) -> LabelImportResult {
        let detail = try await call {
            let output = try await client.returnsCaseImport(
                query: .init(spaceId: spaceID, title: title),
                headers: .init(xFileName: upload.fileName),
                body: .binary(HTTPBody(upload.data))
            )
            return try output.value { output in
                switch output {
                case .created(let created): try created.body.json
                default: try output.ok.body.json
                }
            }
        }
        return LabelImportResult(caseInfo: LabelCaseInfo(detail._case), label: detail.label, alreadyImported: detail.alreadyImported)
    }

    /// `returns_label_create`: a new label for an existing return (it becomes the return's label).
    public func createLabel(_ upload: LabelUpload, caseID: String) async throws(LabelEditorFailure) -> Components.Schemas.ReturnsLabel {
        try await call {
            let output = try await client.returnsLabelCreate(
                path: .init(caseId: caseID),
                headers: .init(xFileName: upload.fileName),
                body: .binary(HTTPBody(upload.data))
            )
            return try output.value { output in
                switch output {
                case .created(let created): try created.body.json
                default: try output.ok.body.json
                }
            }
        }
    }

    /// `returns_label_get`.
    public func label(_ labelID: String) async throws(LabelEditorFailure) -> Components.Schemas.ReturnsLabel {
        try await call {
            try await client.returnsLabelGet(path: .init(labelId: labelID)).value { try $0.ok.body.json }
        }
    }

    /// `returns_case_get`: the return a label belongs to (its shop and actions).
    public func caseInfo(_ caseID: String) async throws(LabelEditorFailure) -> LabelCaseInfo {
        try await call {
            let detail = try await client.returnsCaseGet(path: .init(caseId: caseID)).value { try $0.ok.body.json }
            return LabelCaseInfo(detail._case)
        }
    }

    /// `returns_label_crop_set` with `If-Match` on `version` (412 when someone else saved first).
    public func setCrop(_ crop: LabelCrop, labelID: String, version: Int32) async throws(LabelEditorFailure) -> Components.Schemas.ReturnsLabel {
        try await call {
            try await client.returnsLabelCropSet(
                path: .init(labelId: labelID),
                headers: .init(ifMatch: RowVersion(Int64(version)).ifMatch),
                body: .json(crop.input)
            ).value { try $0.ok.body.json }
        }
    }

    /// `returns_label_page_suggestion`: where Fit puts the frame on a page that has no `suggested`.
    public func suggestion(labelID: String, pageIndex: Int) async throws(LabelEditorFailure) -> Components.Schemas.ReturnsPageSuggestion {
        try await call {
            try await client.returnsLabelPageSuggestion(path: .init(labelId: labelID, pageIndex: Int32(pageIndex))).value { try $0.ok.body.json }
        }
    }

    /// `returns_label_page_preview`: the page as a PNG at most `maxPixels` on its long side.
    public func pagePreview(labelID: String, pageIndex: Int, maxPixels: Int) async throws(LabelEditorFailure) -> Data {
        try await call {
            let body = try await client.returnsLabelPagePreview(
                path: .init(labelId: labelID, pageIndex: Int32(pageIndex)),
                query: .init(maxPx: Int32(LabelPagePreviews.clampedSize(maxPixels)))
            ).value { try $0.ok.body.png }
            return try await Data(collecting: body, upTo: LabelPagePreviews.maxBytes)
        }
    }

    /// `returns_label_preview`: exactly what prints, 812 x 1218 dots in black and white.
    public func labelPreview(labelID: String) async throws(LabelEditorFailure) -> Data {
        try await call {
            let body = try await client.returnsLabelPreview(path: .init(labelId: labelID)).value { try $0.ok.body.png }
            return try await Data(collecting: body, upTo: LabelPagePreviews.maxBytes)
        }
    }

    /// `returns_template_create` with `replace_shop_positions`: the frame becomes the shop's
    /// position for labels of this page size (the name defaults to the shop's).
    public func rememberPosition(labelID: String) async throws(LabelEditorFailure) {
        try await call {
            _ = try await client.returnsTemplateCreate(
                body: .json(.init(labelId: labelID, replaceShopPositions: true))
            ).value { try $0.created.body.json }
        }
    }

    /// Runs one request: a refusal stays a problem, anything without a response is offline.
    func call<Value>(_ request: () async throws -> Value) async throws(LabelEditorFailure) -> Value {
        do {
            return try await request()
        } catch let problem as ThuisProblem {
            throw .problem(problem)
        } catch {
            throw Self.failure(for: error)
        }
    }

    /// A thrown error that is not a problem: a transport failure is offline; a response the app
    /// could not read (an undecodable body) is the server's fault, shown as `internal`.
    static func failure(for error: any Error) -> LabelEditorFailure {
        if let error = error as? ClientError {
            if error.response != nil { return .problem(ThuisProblem(status: 500, code: .internal)) }
            return failure(for: error.underlyingError)
        }
        if error is DecodingError { return .problem(ThuisProblem(status: 500, code: .internal)) }
        return .offline
    }
}
