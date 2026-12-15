import AppCore
import InventoryAppModels
import InventoryStrings
import SwiftUI

/// The sign-in screen (sign-in.md, "First run"): the name, one button, the invite scanner, and
/// why the person is here (signed out, a failure, the old inventory that is safe).
struct SignInScreen: View {
    let reason: SignedOutReason
    @Environment(ThuisContainer.self) private var container
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    var body: some View {
        let session = container.session
        let busy = session.isSigningIn || container.signIn.isRunning
        ScrollView {
            VStack(spacing: 28) {
                Spacer(minLength: dynamicTypeSize.isAccessibilitySize ? 24 : 80)
                VStack(spacing: 16) {
                    BrandMark(size: .large)
                    Text(L10n.Thuis.appName)
                        .font(.largeTitle.weight(.bold))
                        .accessibilityAddTraits(.isHeader)
                    Text(L10n.Thuis.SignIn.tagline)
                        .font(.body)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                if let message {
                    Label {
                        Text(message)
                    } icon: {
                        Image(systemName: "info.circle")
                    }
                    .font(.callout)
                    .padding(14)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 14))
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("sign-in-message")
                }
                VStack(spacing: 14) {
                    Button {
                        Task { await container.signIn.start() }
                    } label: {
                        // The tint is ink: near black in light mode, near white in dark mode,
                        // so the words take the page colour (as the UI kit's primary button).
                        HStack(spacing: 8) {
                            if session.isSigningIn { ProgressView().tint(Color(.systemBackground)) }
                            Text(session.isSigningIn ? L10n.Thuis.SignIn.signingIn : L10n.Thuis.SignIn.button)
                        }
                        .foregroundStyle(Color(.systemBackground))
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .disabled(busy)
                    .accessibilityHint(L10n.Thuis.SignIn.buttonHint)
                    .accessibilityIdentifier("sign-in")

                    Button(L10n.Thuis.SignIn.invite) {
                        container.router.showsInviteScanner = true
                    }
                    .disabled(busy)
                    .accessibilityIdentifier("sign-in-invite")
                }
                if container.hasLegacyInventory {
                    Text(L10n.Thuis.SignIn.legacySafe)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .accessibilityIdentifier("sign-in-legacy")
                }
                Spacer(minLength: 24)
            }
            .padding(.horizontal, 28)
            .frame(maxWidth: 480)
            .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Color(.systemBackground))
        .accessibilityIdentifier("sign-in-screen")
    }

    /// The failure of the last attempt first, else why the person was signed out.
    private var message: String? {
        if let problem = container.session.signInProblem { return problem.text }
        switch reason {
        case .sessionEnded: return L10n.Thuis.SignIn.sessionEnded
        case .accountDisabled: return SignInFailure.accountDisabled.text
        case .none: return nil
        }
    }
}

/// The invite scanner (sign-in screen, Account > Join with an invite): the shared QR scanner;
/// whatever it reads goes to the router, which knows an invite from anything else.
struct InviteScannerSheet: View {
    @Environment(ThuisContainer.self) private var container
    @Environment(\.dismiss) private var dismiss
    @State private var model = QrScannerModel(
        title: L10n.Thuis.Invite.scanTitle,
        permission: .device(purpose: .invite)
    )
    /// Called with the payload; the root's sheet goes to the router by default.
    var onScan: (@MainActor (String) -> Void)?

    var body: some View {
        QrScannerView(model: model, onClose: { dismiss() })
            .onAppear {
                let router = container.router
                let onScan = onScan
                model.onScan = { payload in
                    if let onScan { onScan(payload) } else { router.scanned(payload) }
                }
            }
            .accessibilityIdentifier("invite-scanner")
    }
}

/// After a newcomer's first sign-in: add a passkey now or later (sign-in.md, step 6).
struct PasskeyPrompt: View {
    let url: URL
    @Environment(ThuisContainer.self) private var container
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 20) {
            Image(systemName: "person.badge.key")
                .font(.system(size: 44))
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            Text(L10n.Thuis.Passkey.title)
                .font(.title2.weight(.semibold))
                .accessibilityAddTraits(.isHeader)
            Text(L10n.Thuis.Passkey.body)
                .multilineTextAlignment(.center)
                .foregroundStyle(.secondary)
            VStack(spacing: 10) {
                Button {
                    let signIn = container.signIn
                    dismiss()
                    Task { await signIn.openPasskeys(url) }
                } label: {
                    Text(L10n.Thuis.Passkey.continue)
                        .foregroundStyle(Color(.systemBackground))
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .accessibilityIdentifier("passkey-continue")
                Button(L10n.Thuis.Passkey.later) { dismiss() }
                    .controlSize(.large)
                    .accessibilityIdentifier("passkey-later")
            }
        }
        .padding(28)
        .presentationDetents([.medium, .large])
    }
}
