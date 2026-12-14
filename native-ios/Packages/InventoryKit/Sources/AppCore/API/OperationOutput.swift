import Foundation
import OpenAPIRuntime
import ThuisAPI

/// Every generated `Operations.<Name>.Output` (the conformances are written by
/// `scripts/openapi/outputs.mjs` into `ThuisOperationOutputs.generated.swift`), so areas need no
/// `switch` over each operation's statuses (docs/thuis/api-client.md, "Making requests"):
///
/// ```swift
/// let me = try await client.meGet().value { try $0.ok.body.json }
/// try await client.identitySessionsRevoke(path: .init(id: id)).value { _ = try $0.noContent }
/// ```
///
/// The closure picks the success case (the generated accessors throw for any other case). When it
/// throws, the output is turned into a ``ThuisProblem``: a documented problem body as the server
/// sent it (with `Retry-After` when the response had one), an undocumented status as that status's
/// code with no reason. Transport errors (`URLError`) are not problems and are thrown as they are
/// by the client call itself (offline is shown as offline, cache-and-sync.md).
public protocol ThuisOperationOutput: Sendable {}

extension ThuisOperationOutput {
    /// The success value, or the refusal as a ``ThuisProblem``.
    public func value<Value>(_ success: (Self) throws -> Value) throws(ThuisProblem) -> Value {
        do {
            return try success(self)
        } catch {
            throw problem
        }
    }

    /// This output as a problem (meaningful when it is not the success case).
    public var problem: ThuisProblem {
        ThuisProblem(output: self)
    }
}

extension ThuisProblem {
    /// Reads any generated output: the documented `application/problem+json` body wherever it is,
    /// the `Retry-After` header when its headers have one, else the status of an undocumented
    /// response (`.undocumented(statusCode:_:)`) as that status's code.
    public init(output: some ThuisOperationOutput) {
        var found = OutputProbe()
        found.visit(output, depth: 0)
        if let problem = found.problem {
            self.init(problem, retryAfter: found.retryAfter)
        } else {
            let status = found.statusCode ?? 0
            self.init(status: status, code: ProblemCode(status: status), retryAfter: found.retryAfter)
        }
    }
}

extension ProblemCode {
    /// The kernel's code for an HTTP status (backend CONVENTIONS §5), for responses without a body.
    public init(status: Int) {
        switch status {
        case 401: self = .unauthenticated
        case 403: self = .forbidden
        case 404: self = .notFound
        case 405: self = .methodNotAllowed
        case 409: self = .conflict
        case 412: self = .preconditionFailed
        case 413: self = .payloadTooLarge
        case 415: self = .unsupportedMediaType
        case 400, 422: self = .invalid
        case 428: self = .preconditionRequired
        case 429: self = .tooManyRequests
        case 502, 503, 504: self = .unavailable
        case 500: self = .internal
        default: self = .unknown
        }
    }
}

/// Walks a generated output with `Mirror` (the outputs are plain enums and structs) for the three
/// things a problem needs. Bounded depth: the generated values are shallow.
private struct OutputProbe {
    var problem: Components.Schemas.Problem?
    var retryAfter: Int?
    var statusCode: Int?

    mutating func visit(_ value: Any, depth: Int) {
        guard depth < 8, problem == nil || retryAfter == nil else { return }
        if let problem = value as? Components.Schemas.Problem {
            if self.problem == nil { self.problem = problem }
            return
        }
        if value is HTTPBody || value is Data || value is String { return }
        for child in Mirror(reflecting: value).children {
            switch child.label {
            case "retryAfter":
                if retryAfter == nil { retryAfter = Self.integer(child.value) }
            case "statusCode":
                if statusCode == nil { statusCode = Self.integer(child.value) }
            default:
                visit(child.value, depth: depth + 1)
            }
        }
    }

    private static func integer(_ value: Any) -> Int? {
        if let value = value as? Int { return value }
        if let value = value as? Int64 { return Int(value) }
        if let value = value as? Int32 { return Int(value) }
        // An optional header: unwrap through the mirror.
        let mirror = Mirror(reflecting: value)
        if mirror.displayStyle == .optional, let inner = mirror.children.first?.value { return integer(inner) }
        return nil
    }
}
