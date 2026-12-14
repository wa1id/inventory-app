import Foundation
import InventoryStrings

// Core's words for refusals (docs/thuis/README.md, "Strings"): the text of each problem code, for
// a refusal without a reason or with one no area knows, and the sign-in callback's failures.
// Core has no reasons of its own today; an `identity.*`, `authz.*` or `platform.*` reason that
// appears is core's and gets a provider here.

extension ProblemTexts {
    /// The app's registry: core's code texts as the fallback, in the app's language. Each area then
    /// registers its provider (the composition root does it, README "How the areas meet").
    public static func thuis(language: String) -> ProblemTexts {
        ProblemTexts(language: language) { problem in CoreProblemTexts.text(for: problem.code) }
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

extension SignInFailure {
    /// What the sign-in screen says (sign-in.md, "Sign-in failures").
    public var text: String {
        switch self {
        case .notInvited: L10n.Thuis.SignIn.Failed.notInvited
        case .inviteInvalid: L10n.Thuis.SignIn.Failed.inviteInvalid
        case .accountDisabled: L10n.Thuis.SignIn.Failed.accountDisabled
        case .accountInUse: L10n.Thuis.SignIn.Failed.accountInUse
        case .wrongAccount: L10n.Thuis.SignIn.Failed.wrongAccount
        case .accessDenied: L10n.Thuis.SignIn.Failed.accessDenied
        case .expired: L10n.Thuis.SignIn.Failed.expired
        case .signInFailed: L10n.Thuis.SignIn.Failed.signInFailed
        case .temporarilyUnavailable: L10n.Thuis.SignIn.Failed.temporarilyUnavailable
        }
    }
}
