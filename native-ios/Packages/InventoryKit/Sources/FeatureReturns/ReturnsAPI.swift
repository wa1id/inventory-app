import AppCore
import Foundation
import InventoryStrings
import LabelEditor
import OpenAPIRuntime
import ThuisAPI

/// Why a returns request did not succeed: a refusal the server explained, or no answer at all.
public enum ReturnsFailure: Error, Sendable, Hashable {
    case problem(ThuisProblem)
    case offline

    /// What the person reads: the registry's text for a refusal, core's "Needs internet" offline.
    @MainActor
    public func text(_ texts: ProblemTexts) -> String {
        switch self {
        case .problem(let problem): texts.text(for: problem)
        case .offline: L10n.Thuis.needsInternet
        }
    }

    public var problem: ThuisProblem? {
        if case .problem(let problem) = self { problem } else { nil }
    }

    public var reason: String? { problem?.reason }
    public var status: Int? { problem?.status }

    /// 412: someone changed the row first (api-client.md, "Versions").
    public var isPreconditionFailed: Bool { status == 412 }
    /// 404: the return is gone (deleted, or no longer shared).
    public var isNotFound: Bool { status == 404 }
}

/// A case as the server sent it, with its label and whether the import found it again.
public typealias ReturnsCase = Components.Schemas.ReturnsCase
public typealias ReturnsCaseDetail = Components.Schemas.ReturnsCaseDetail
public typealias ReturnsSummary = Components.Schemas.ReturnsSummary
public typealias ReturnsTimelineEntry = Components.Schemas.PageReturnsTimelineEntry.ItemsPayloadPayload
public typealias ReturnsShop = Components.Schemas.ReturnsShop
public typealias ReturnsTemplate = Components.Schemas.ReturnsTemplate

/// One page of a list, as `returns_case_list` sends it.
public struct ReturnsPage: Sendable, Hashable {
    public var items: [ReturnsCase]
    public var nextAfter: String?

    public init(items: [ReturnsCase], nextAfter: String?) {
        self.items = items
        self.nextAfter = nextAfter
    }
}

/// The returns requests (backend contracts/returns.md), each turning the generated output into
/// its value or a ``ReturnsFailure``. Stateless; the store and the actions hold one.
public struct ReturnsAPI: Sendable {
    public let client: Client

    public init(client: Client) {
        self.client = client
    }

    /// The person's list filter as the server's word.
    public func list(filter: ReturnsFilter, selection: SpaceSelection, after: String?, limit: Int32 = 50) async throws(ReturnsFailure) -> ReturnsPage {
        try await call {
            let page = try await client.returnsCaseList(query: .init(
                scope: selection.listScope,
                spaceId: selection.spaceID,
                status: filter.serverFilter,
                sort: .due,
                limit: limit,
                after: after
            )).value { try $0.ok.body.json }
            return ReturnsPage(items: page.items, nextAfter: page.nextAfter)
        }
    }

    /// The money waiting for the selection: with one space chosen, that space's own figures
    /// (`space_id`, drop-off ones included; backend returns.md, "Money waiting").
    public func summary(selection: SpaceSelection) async throws(ReturnsFailure) -> ReturnsSummary {
        try await call {
            try await client.returnsSummaryGet(query: .init(scope: selection.listScope, spaceId: selection.spaceID)).value { try $0.ok.body.json }
        }
    }

    public func detail(caseID: String) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseGet(path: .init(caseId: caseID)).value { try $0.ok.body.json }
        }
    }

    /// The whole timeline, oldest first, up to `maxPages` pages of 100.
    public func timeline(caseID: String, maxPages: Int = 10) async throws(ReturnsFailure) -> [ReturnsTimelineEntry] {
        try await call {
            var entries: [ReturnsTimelineEntry] = []
            var after: String?
            for _ in 0..<maxPages {
                let page = try await client.returnsCaseTimeline(path: .init(caseId: caseID), query: .init(limit: 100, after: after)).value { try $0.ok.body.json }
                entries.append(contentsOf: page.items)
                guard let next = page.nextAfter else { break }
                after = next
            }
            return entries
        }
    }

    public func create(_ body: Components.Schemas.ReturnsCaseCreate) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseCreate(body: .json(body)).value { try $0.created.body.json }
        }
    }

    public func update(caseID: String, version: Int32, _ body: Components.Schemas.ReturnsCaseUpdate) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseUpdate(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version)), body: .json(body)).value { try $0.ok.body.json }
        }
    }

    public func dropOff(caseID: String, version: Int32, _ body: Components.Schemas.ReturnsDropOff) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseDropOff(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version)), body: .json(body)).value { try $0.ok.body.json }
        }
    }

    public func refund(caseID: String, version: Int32, _ body: Components.Schemas.ReturnsRefund) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseRefund(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version)), body: .json(body)).value { try $0.ok.body.json }
        }
    }

    public func dispute(caseID: String, version: Int32, note: String?) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseDispute(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version)), body: .json(.init(note: note))).value { try $0.ok.body.json }
        }
    }

    public func cancel(caseID: String, version: Int32, note: String?) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseCancel(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version)), body: .json(.init(note: note))).value { try $0.ok.body.json }
        }
    }

    public func reopen(caseID: String, version: Int32) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseReopen(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version))).value { try $0.ok.body.json }
        }
    }

    public func delete(caseID: String, version: Int32) async throws(ReturnsFailure) {
        try await call {
            try await client.returnsCaseDelete(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version))).value { _ = try $0.noContent }
        }
    }

    /// Restores a deleted case; `version` is the deleted row's (the delete's version + 1).
    public func restore(caseID: String, version: Int32) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseRestore(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version))).value { try $0.ok.body.json }
        }
    }

    /// `POST /api/v1/files?space_id=`: a new file of the person's own, for one receipt.
    public func upload(_ upload: LabelUpload, spaceID: String) async throws(ReturnsFailure) -> String {
        try await call {
            try await client.platformFilesUpload(
                query: .init(spaceId: spaceID),
                headers: .init(xFileName: upload.fileName),
                body: .binary(HTTPBody(upload.data))
            ).value { try $0.created.body.json.id }
        }
    }

    public func setReceipt(caseID: String, fileID: String) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseReceiptSet(path: .init(caseId: caseID), body: .json(.init(fileId: fileID))).value { try $0.ok.body.json }
        }
    }

    public func removeReceipt(caseID: String) async throws(ReturnsFailure) {
        try await call {
            try await client.returnsCaseReceiptDelete(path: .init(caseId: caseID)).value { _ = try $0.noContent }
        }
    }

    /// A file's bytes (a receipt), at most 25 MiB.
    public func fileContent(fileID: String) async throws(ReturnsFailure) -> Data {
        try await call {
            let body = try await client.platformFilesContent(path: .init(id: fileID)).value { try $0.ok.body.binary }
            return try await Data(collecting: body, upTo: 25 * 1024 * 1024)
        }
    }

    /// The case a print job belongs to (`returns_print_find`).
    public func printFind(jobID: String) async throws(ReturnsFailure) -> Components.Schemas.ReturnsPrint {
        try await call {
            try await client.returnsPrintFind(query: .init(printJobId: jobID)).value { try $0.ok.body.json }
        }
    }

    public func shops() async throws(ReturnsFailure) -> [ReturnsShop] {
        try await call {
            var shops: [ReturnsShop] = []
            var after: String?
            for _ in 0..<20 {
                let page = try await client.returnsShopList(query: .init(limit: 100, after: after)).value { try $0.ok.body.json }
                shops.append(contentsOf: page.items.compactMap { Self.convert($0) })
                guard let next = page.nextAfter else { break }
                after = next
            }
            return shops
        }
    }

    public func templates() async throws(ReturnsFailure) -> [ReturnsTemplate] {
        try await call {
            var templates: [ReturnsTemplate] = []
            var after: String?
            for _ in 0..<20 {
                let page = try await client.returnsTemplateList(query: .init(limit: 100, after: after)).value { try $0.ok.body.json }
                templates.append(contentsOf: page.items.compactMap { Self.convert($0) })
                guard let next = page.nextAfter else { break }
                after = next
            }
            return templates
        }
    }

    public func updateShop(shopID: String, version: Int32, _ body: Components.Schemas.ReturnsShopUpdate) async throws(ReturnsFailure) -> ReturnsShop {
        try await call {
            try await client.returnsShopUpdate(path: .init(shopId: shopID), headers: .init(ifMatch: Self.ifMatch(version)), body: .json(body)).value { try $0.ok.body.json }
        }
    }

    public func deleteTemplate(templateID: String, version: Int32) async throws(ReturnsFailure) {
        try await call {
            try await client.returnsTemplateDelete(path: .init(templateId: templateID), headers: .init(ifMatch: Self.ifMatch(version))).value { _ = try $0.noContent }
        }
    }

    public func printerStatus() async throws(ReturnsFailure) -> Components.Schemas.PrinterStatus {
        try await call {
            try await client.printingStatusGet().value { try $0.ok.body.json }
        }
    }

    /// A list page's inline copy of a schema as the schema itself (the same JSON).
    static func convert<From: Encodable, To: Decodable>(_ value: From) -> To? {
        guard let data = try? ThuisJSON.encoder.encode(value) else { return nil }
        return try? ThuisJSON.decoder.decode(To.self, from: data)
    }

    static func ifMatch(_ version: Int32) -> String {
        RowVersion(Int64(version)).ifMatch
    }

    func call<Value>(_ request: () async throws -> Value) async throws(ReturnsFailure) -> Value {
        do {
            return try await request()
        } catch let problem as ThuisProblem {
            throw .problem(problem)
        } catch {
            throw Self.failure(for: error)
        }
    }

    /// A thrown error that is not a problem: a transport failure is offline; a response the app
    /// could not read is the server's fault, shown as `internal`.
    static func failure(for error: any Error) -> ReturnsFailure {
        if let error = error as? ClientError {
            if error.response != nil { return .problem(ThuisProblem(status: 500, code: .internal)) }
            return failure(for: error.underlyingError)
        }
        if error is DecodingError { return .problem(ThuisProblem(status: 500, code: .internal)) }
        return .offline
    }
}

/// The list filters, as the console's (Open, Late, Done, All).
public enum ReturnsFilter: String, Sendable, Hashable, CaseIterable, Identifiable {
    case open, late, done, all

    public var id: String { rawValue }

    var serverFilter: Components.Schemas.ReturnsCaseFilter {
        switch self {
        case .open: .open
        case .late: .overdue
        case .done: .done
        case .all: .all
        }
    }
}
