import AppCore
import InventoryStorage
import InventoryStrings
import SwiftUI
import ThuisAPI

/// Account as a sheet from the account button (core.md, "Account"): the person and their spaces,
/// Sessions, Passkeys, the areas' rows, Privacy, the old backup code, Join with an invite, Sign
/// out.
struct AccountSheet: View {
    @Environment(ThuisContainer.self) private var container

    var body: some View {
        @Bindable var router = container.router
        NavigationStack(path: $router.accountPath) {
            AccountScreen()
                .navigationDestination(for: AccountPage.self) { page in
                    switch page {
                    case .sessions: SessionsScreen()
                    case .privacy: ThuisPrivacyScreen()
                    }
                }
        }
        .modifier(ThuisRouterPrompts(active: container.router.showsAccount))
        .onDisappear { container.router.accountPath = [] }
    }
}

struct AccountScreen: View {
    @Environment(ThuisContainer.self) private var container
    @Environment(SignedInScope.self) private var scope
    @Environment(\.dismiss) private var dismiss
    @State private var showsScanner = false
    @State private var oldBackupCode: String?
    @State private var copied = false

    var body: some View {
        let me = scope.account.me
        List {
            if let me {
                Section {
                    HStack(spacing: 14) {
                        Initials(name: me.user.displayName, size: 52)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(me.user.displayName)
                                .font(.title3.weight(.semibold))
                            if me.user.isAdmin {
                                Text(L10n.Thuis.Account.admin)
                                    .font(.subheadline)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                    .padding(.vertical, 4)
                    .accessibilityElement(children: .combine)
                }
                Section(L10n.Thuis.Account.spaces) {
                    ForEach(Self.ordered(me.spaces), id: \.id) { space in
                        MemberSpaceRow(space: space)
                    }
                }
            }
            Section {
                NavigationLink(value: AccountPage.sessions) {
                    Label(L10n.Thuis.Account.sessions, systemImage: "iphone.and.arrow.forward")
                }
                .accessibilityIdentifier("account-sessions")
                // Whenever /me names the identity provider's account page (sign-in.md, "Passkeys").
                if let passkeys = me?.accountPage {
                    Button {
                        Task { await container.signIn.openPasskeys(passkeys) }
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Label(L10n.Thuis.Account.passkeys, systemImage: "person.badge.key")
                            Text(L10n.Thuis.Account.passkeysHint)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .accessibilityIdentifier("account-passkeys")
                }
                NavigationLink(value: AccountPage.privacy) {
                    Label(L10n.Thuis.Account.privacy, systemImage: "hand.raised")
                }
                .accessibilityIdentifier("account-privacy")
            }
            ForEach(scope.tabs, id: \.module.key) { tab in
                if let rows = tab.views.accountRows() {
                    Section(ThuisShell.title(for: tab.module.key)) {
                        rows
                    }
                }
            }
            if let oldBackupCode {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(oldBackupCode)
                            .font(.body.monospaced())
                            .textSelection(.enabled)
                            .accessibilityIdentifier("account-old-backup-code")
                        Button(L10n.Thuis.Account.copy) {
                            UIPasteboard.general.string = oldBackupCode
                            copied = true
                        }
                        .buttonStyle(.bordered)
                        .sensoryFeedback(.success, trigger: copied)
                    }
                } header: {
                    Text(L10n.Thuis.Account.oldBackupCode)
                } footer: {
                    Text(L10n.Thuis.Account.oldBackupCodeBody)
                }
            }
            Section {
                Button {
                    showsScanner = true
                } label: {
                    Label(L10n.Thuis.Account.joinInvite, systemImage: "qrcode.viewfinder")
                }
                .accessibilityIdentifier("account-join-invite")
                Button(role: .destructive) {
                    container.router.askToSignOut()
                } label: {
                    Label(L10n.Thuis.Account.signOut, systemImage: "rectangle.portrait.and.arrow.right")
                }
                .accessibilityIdentifier("account-sign-out")
            } footer: {
                Text(L10n.Thuis.Account.version(version: container.appVersion))
                    .frame(maxWidth: .infinity)
                    .padding(.top, 12)
            }
        }
        .navigationTitle(L10n.Thuis.Account.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button(L10n.Common.close) { dismiss() }
                    .accessibilityIdentifier("account-close")
            }
        }
        .sheet(isPresented: $showsScanner) {
            InviteScannerSheet { payload in
                showsScanner = false
                container.router.scanned(payload)
            }
        }
        .task {
            guard !container.isDemo else { return }
            oldBackupCode = RecoveryCodeStore(keychain: ExpoCompatibleKeychain()).load()
        }
        .accessibilityIdentifier("account")
    }

    /// Personal first, then the shared spaces in `/me`'s order.
    static func ordered(_ spaces: [Components.Schemas.MeSpace]) -> [Components.Schemas.MeSpace] {
        spaces.filter { $0.kind == .personal } + spaces.filter { $0.kind != .personal }
    }
}

/// A space with the person's role in it, and until when for a membership that ends.
private struct MemberSpaceRow: View {
    let space: Components.Schemas.MeSpace
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // The role beside the name, or under it at the accessibility text sizes.
        let stacked = typeSize.isAccessibilitySize
        let layout = stacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout())
        layout {
            Label(space.name, systemImage: space.kind == .personal ? "person" : "person.2")
            if !stacked { Spacer() }
            VStack(alignment: stacked ? .leading : .trailing, spacing: 2) {
                Text(Self.role(space.role))
                    .foregroundStyle(.secondary)
                if let until = space.expiresAt {
                    Text(L10n.Thuis.Account.until(date: until.formatted(date: .abbreviated, time: .omitted)))
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .accessibilityElement(children: .combine)
    }

    static func role(_ role: Components.Schemas.SpaceRole) -> String {
        switch role {
        case .owner: L10n.Thuis.Account.Roles.owner
        case .editor: L10n.Thuis.Account.Roles.editor
        case .viewer: L10n.Thuis.Account.Roles.viewer
        }
    }
}
