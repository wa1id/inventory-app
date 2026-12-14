import AppCore
import AuthenticationServices
import InventoryAppModels
import InventoryStrings
import SwiftUI

/// The window's content (sign-in.md, "First run"): the mark while the Keychain is read, the
/// sign-in screen, or the shell. The questions the router asks and the scanner hang here, so
/// they work signed in and out.
struct ThuisRootView: View {
    @Environment(ThuisContainer.self) private var container
    @Environment(\.webAuthenticationSession) private var webAuthenticationSession

    var body: some View {
        @Bindable var router = container.router
        ZStack {
            switch container.session.state {
            case .loading:
                ThuisLaunchView()
            case .signedOut(let reason):
                SignInScreen(reason: reason)
            case .signedIn:
                if let scope = container.scope {
                    ThuisShell(scope: scope)
                        .environment(scope)
                } else {
                    ThuisLaunchView()
                }
            }
        }
        .environment(container.connectivity)
        .modifier(ThuisRouterPrompts(active: !router.showsAccount))
        .sheet(isPresented: $router.showsInviteScanner) {
            InviteScannerSheet()
        }
        .sheet(isPresented: passkeyOffer) {
            if let url = container.session.passkeySetupOffer {
                PasskeyPrompt(url: url)
            }
        }
        .task {
            container.signIn.attach(webAuthenticationSession)
            await container.launch()
        }
    }

    /// The passkey prompt shows once, signed in, after a newcomer's first sign-in.
    private var passkeyOffer: Binding<Bool> {
        Binding(
            get: { container.session.passkeySetupOffer != nil && container.scope != nil },
            set: { shown in if !shown { container.session.passkeyOfferHandled() } }
        )
    }
}

/// The router's questions and messages, attached where they can show: at the root, and inside
/// Account's sheet while it is up (an alert cannot show from under a sheet).
struct ThuisRouterPrompts: ViewModifier {
    let active: Bool
    @Environment(ThuisContainer.self) private var container

    func body(content: Content) -> some View {
        let router = container.router
        content
            .alert(
                router.signOutQuestion?.title ?? "",
                isPresented: Binding(
                    get: { active && router.signOutQuestion != nil },
                    set: { if !$0 { router.signOutQuestion = nil } }
                ),
                presenting: router.signOutQuestion
            ) { question in
                Button(question.confirm, role: .destructive) { router.signOutConfirmed(question) }
                Button(L10n.Common.cancel, role: .cancel) {}
            } message: { question in
                Text(question.message)
            }
            .alert(
                router.noticeDetail?.title ?? "",
                isPresented: Binding(
                    get: { active && router.noticeDetail != nil },
                    set: { if !$0 { router.noticeDetail = nil } }
                ),
                presenting: router.noticeDetail
            ) { _ in
                Button(L10n.Thuis.ok, role: .cancel) {}
            } message: { detail in
                Text(detail.message)
            }
            .alert(
                router.message ?? "",
                isPresented: Binding(
                    get: { active && router.message != nil },
                    set: { if !$0 { router.message = nil } }
                )
            ) {
                Button(L10n.Thuis.ok, role: .cancel) {}
            }
    }
}

/// The mark while the Keychain and the cache are read; the caption only after 400 ms, in a line
/// kept from the start so the mark never moves.
struct ThuisLaunchView: View {
    @State private var caption = DelayedFlag(delay: .milliseconds(Motion.delay.bootCaption))

    var body: some View {
        VStack(spacing: 24) {
            BrandMark()
            Text(L10n.Thuis.opening)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .opacity(caption.value ? 1 : 0)
                .accessibilityHidden(!caption.value)
        }
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(.systemBackground))
        .onAppear { caption.setActive(true) }
        .onDisappear { caption.setActive(false) }
        .accessibilityIdentifier("thuis-launch")
    }
}
