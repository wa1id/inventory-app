import Foundation
import InventoryStrings

// Core's words for refusals (docs/thuis/README.md, "Strings"): the text of each problem code, for
// a refusal without a reason or with one no area knows, and the `identity.*` reasons, which are
// core's own.

extension ProblemTexts {
    /// The app's registry: core's code texts as the fallback, in the app's language. Each area then
    /// registers its provider (the composition root does it, README "How the areas meet").
    public static func thuis(language: String) -> ProblemTexts {
        let texts = ProblemTexts(language: language) { problem in CoreProblemTexts.text(for: problem.code) }
        texts.register(IdentityProblemTexts())
        return texts
    }
}

/// The code texts (api-client.md, "Problems").
public enum CoreProblemTexts {
    public static func text(for code: ProblemCode) -> String {
        switch code {
        case .unauthenticated: L10n.Thuis.Problems.unauthenticated
        case .forbidden: L10n.Thuis.Problems.forbidden
        case .notFound: L10n.Thuis.Problems.notFound
        case .conflict: L10n.Thuis.Problems.conflict
        case .preconditionFailed: L10n.Thuis.Problems.preconditionFailed
        case .payloadTooLarge: L10n.Thuis.Problems.payloadTooLarge
        case .unsupportedMediaType: L10n.Thuis.Problems.unsupportedMediaType
        case .invalid: L10n.Thuis.Problems.invalid
        case .tooManyRequests: L10n.Thuis.Problems.tooManyRequests
        case .unavailable: L10n.Thuis.Problems.unavailable
        // 428 is a bug (an edit without If-Match), 405 too: neither is the person's to fix.
        case .internal, .preconditionRequired, .methodNotAllowed, .unknown: L10n.Thuis.Problems.internal
        }
    }
}

/// The texts of core's reasons (`Tests/AppCoreTests/Fixtures/reasons.txt` is what the server sends;
/// a test keeps the two equal).
public struct IdentityProblemTexts: ProblemTextProvider {
    public init() {}

    public let reasons: Set<String> = ["identity.browser_sign_in_gone", "identity.invite_invalid"]

    public func text(for problem: ThuisProblem) -> String? {
        switch problem.reason {
        case "identity.browser_sign_in_gone": L10n.Thuis.BrowserSignIn.gone
        case "identity.invite_invalid": L10n.Thuis.SignIn.Failed.codeInvalid
        default: nil
        }
    }
}
