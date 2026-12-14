import AppCore
import AuthenticationServices
import Observation
import SwiftUI

/// Runs a sign-in in the system's web sheet (docs/thuis/sign-in.md, "Sign-in"): the login or
/// invite URL, the `thuis://auth/callback`, then the session model's token exchange. The root
/// view hands it SwiftUI's `webAuthenticationSession` (it needs the window).
@MainActor
@Observable
final class SignInCoordinator {
    /// A web sheet is up (the sign-in screen disables its buttons).
    private(set) var isRunning = false

    @ObservationIgnored private let session: SessionModel
    @ObservationIgnored private let config: ThuisConfig
    @ObservationIgnored private var web: WebAuthenticationSession?
    /// The attempt in progress, for a callback that arrives through `onOpenURL` instead.
    @ObservationIgnored private var pending: SignInRequest?

    init(session: SessionModel, config: ThuisConfig) {
        self.session = session
        self.config = config
    }

    func attach(_ web: WebAuthenticationSession) {
        self.web = web
    }

    /// "Sign in" (no invite) or an invite's code.
    func start(invite code: String? = nil) async {
        guard !isRunning, let web else { return }
        let request = SignInRequest.make()
        let url = code.flatMap { request.inviteURL(origin: config.origin, code: $0) } ?? request.loginURL(origin: config.origin)
        guard let url else { return }
        session.clearSignInProblem()
        pending = request
        isRunning = true
        defer { isRunning = false }
        do {
            let callback = try await web.authenticate(
                using: url,
                callback: .customScheme(ThuisConfig.callbackScheme),
                preferredBrowserSession: .shared,
                additionalHeaderFields: [:]
            )
            await handle(callback)
        } catch {
            // Cancelling shows nothing (sign-in.md); anything else is the sheet failing to show.
            pending = nil
        }
    }

    /// A callback URL (from the web sheet or `onOpenURL`). A wrong or missing `state` is ignored.
    func handle(_ url: URL) async {
        guard let request = pending, let callback = SignInCallback(url: url, expecting: request) else { return }
        pending = nil
        switch callback {
        case .code(let code): await session.completeSignIn(code: code, request: request)
        case .failed(let failure): await session.signInFailed(failure)
        }
    }

    /// The passkey page (sign-in.md step 6, Account's Passkeys). Pocket ID's page never calls
    /// back: every ending counts as "maybe done", with no error and no retry prompt.
    func openPasskeys(_ url: URL) async {
        guard let web else { return }
        _ = try? await web.authenticate(
            using: url,
            callback: .customScheme(ThuisConfig.callbackScheme),
            preferredBrowserSession: .shared,
            additionalHeaderFields: [:]
        )
    }
}
