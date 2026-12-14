import Foundation
import Synchronization
import ThuisAPI

/// A refusal from the server: its `application/problem+json` body (docs/thuis/api-client.md,
/// "Problems"). The app never shows `title` or `detail` (English, for logs); it shows the text
/// its ``ProblemTexts`` registry has for `reason`, else for `code`.
public struct ThuisProblem: Error, Sendable, Hashable {
    /// The HTTP status.
    public var status: Int
    /// The kernel's stable code.
    public var code: ProblemCode
    /// `<module>.<reason>` (`returns.already_refunded`), nil for kernel refusals (403, 404, 412, 428).
    public var reason: String?
    /// The reason's values (`field`, `max`, `minutes`, ...), all strings.
    public var params: [String: String]
    /// The problem type URI (`/problems/recently-printed`), for the few flows that branch on it.
    public var type: String
    /// English, for logs only.
    public var title: String
    /// `Retry-After` in seconds, when the server sent one (429, 503).
    public var retryAfter: Int?

    public init(
        status: Int,
        code: ProblemCode,
        reason: String? = nil,
        params: [String: String] = [:],
        type: String = "about:blank",
        title: String = "",
        retryAfter: Int? = nil
    ) {
        self.status = status
        self.code = code
        self.reason = reason
        self.params = params
        self.type = type
        self.title = title
        self.retryAfter = retryAfter
    }

    /// From the generated schema.
    public init(_ problem: Components.Schemas.Problem, retryAfter: Int? = nil) {
        self.init(
            status: Int(problem.status),
            code: ProblemCode(rawValue: problem.code) ?? .unknown,
            reason: problem.reason,
            params: problem.params?.additionalProperties ?? [:],
            type: problem._type,
            title: problem.title,
            retryAfter: retryAfter
        )
    }

    /// The module the reason belongs to (`returns` for `returns.too_long`), nil without a reason.
    public var module: String? {
        reason?.split(separator: ".", maxSplits: 1).first.map(String.init)
    }
}

/// The kernel's problem codes (backend CONVENTIONS §5).
public enum ProblemCode: String, Sendable, Hashable, CaseIterable {
    case unauthenticated
    case forbidden
    case notFound = "not_found"
    case methodNotAllowed = "method_not_allowed"
    case conflict
    case preconditionFailed = "precondition_failed"
    case payloadTooLarge = "payload_too_large"
    case unsupportedMediaType = "unsupported_media_type"
    case invalid
    case preconditionRequired = "precondition_required"
    case tooManyRequests = "too_many_requests"
    case unavailable
    case `internal`
    /// A code this build does not know: shown as the generic "something went wrong" text.
    case unknown
}

/// The text one area shows for its module's reasons (docs/thuis/README.md, "Strings").
/// Each area registers one provider for the reasons it owns; a provider returns nil for a
/// reason it does not know, and the registry falls back to the code's text.
public protocol ProblemTextProvider: Sendable {
    /// The reasons this provider covers, `<module>.<reason>`: the registry checks that no two
    /// providers claim the same one, and a test checks the list against the server's.
    var reasons: Set<String> { get }
    /// The localised text for a problem whose `reason` is in ``reasons``.
    func text(for problem: ThuisProblem) -> String?
}

/// Every area's problem texts, consulted by ``text(for:)``. Owned by core; areas only register.
public final class ProblemTexts: Sendable {
    private let providers = Mutex<[any ProblemTextProvider]>([])
    private let fallback: @Sendable (ThuisProblem) -> String

    /// - Parameter fallback: the text for a code (core's `L10n.Thuis.Problems.*`).
    public init(fallback: @escaping @Sendable (ThuisProblem) -> String) {
        self.fallback = fallback
    }

    /// Adds an area's provider. Registering a reason twice is a programming error, caught in tests
    /// through ``overlappingReasons``.
    public func register(_ provider: any ProblemTextProvider) {
        providers.withLock { $0.append(provider) }
    }

    /// Reasons more than one provider claims (empty when the registry is sound).
    public var overlappingReasons: Set<String> {
        providers.withLock { list in
            var seen = Set<String>()
            var twice = Set<String>()
            for provider in list {
                for reason in provider.reasons where !seen.insert(reason).inserted { twice.insert(reason) }
            }
            return twice
        }
    }

    /// What the app shows for `problem`.
    public func text(for problem: ThuisProblem) -> String {
        if let reason = problem.reason {
            let provider = providers.withLock { list in list.first { $0.reasons.contains(reason) } }
            if let text = provider?.text(for: problem) { return text }
        }
        return fallback(problem)
    }
}
