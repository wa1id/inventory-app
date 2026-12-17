import AppCore
import Foundation
import InventoryStrings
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

    /// One page of the list: `filter` as the server's word, newest first (`next_after` is the
    /// last case's id).
    public func list(filter: ReturnsFilter, selection: SpaceSelection, after: String?, limit: Int32 = 50) async throws(ReturnsFailure) -> ReturnsPage {
        try await call {
            let page = try await client.returnsCaseList(query: .init(
                scope: selection.listScope,
                spaceId: selection.spaceID,
                filter: filter.serverFilter,
                limit: limit,
                after: after
            )).value { try $0.ok.body.json }
            return ReturnsPage(items: page.items, nextAfter: page.nextAfter)
        }
    }

    /// The money waiting for the selection: with one space chosen, that space's own figures
    /// (`space_id`; backend returns.md, "Summary").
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

    public func update(caseID: String, version: Int32, _ body: Components.Schemas.ReturnsCaseUpdate) async throws(ReturnsFailure) -> ReturnsCaseDetail {
        try await call {
            try await client.returnsCaseUpdate(path: .init(caseId: caseID), headers: .init(ifMatch: Self.ifMatch(version)), body: .json(body)).value { try $0.ok.body.json }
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

    /// The case a print job belongs to (`returns_print_find`).
    public func printFind(jobID: String) async throws(ReturnsFailure) -> Components.Schemas.ReturnsPrint {
        try await call {
            try await client.returnsPrintFind(query: .init(printJobId: jobID)).value { try $0.ok.body.json }
        }
    }

    public func printerStatus() async throws(ReturnsFailure) -> Components.Schemas.PrinterStatus {
        try await call {
            try await client.printingStatusGet().value { try $0.ok.body.json }
        }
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

/// The list filters, as the console's: the returns whose refund is not marked as received, or
/// all of them.
public enum ReturnsFilter: String, Sendable, Hashable, CaseIterable, Identifiable {
    case waiting, all

    public var id: String { rawValue }

    /// The filter's name in the picker.
    public var title: String {
        switch self {
        case .waiting: L10n.Returns.List.Filters.waiting
        case .all: L10n.Returns.List.Filters.all
        }
    }

    var serverFilter: Components.Schemas.ReturnsCaseFilter {
        switch self {
        case .waiting: .waiting
        case .all: .all
        }
    }
}
