import AppCore
import InventoryStrings
import SwiftUI

/// Account > Sessions: this phone, the person's other phones and browsers, and signing those out.
struct SessionsScreen: View {
    @Environment(ThuisContainer.self) private var container
    @Environment(SignedInScope.self) private var scope
    @State private var model: SessionsModel?
    @State private var toRevoke: SessionsModel.Session?

    var body: some View {
        List {
            if let model {
                if model.loadFailed {
                    Label(L10n.Thuis.Sessions.loadFailed, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.secondary)
                }
                if let problem = model.revokeProblem {
                    Text(scope.problemTexts.text(for: problem))
                        .foregroundStyle(.red)
                }
                Section {
                    ForEach(model.sessions, id: \.id) { session in
                        SessionRow(session: session) {
                            toRevoke = session
                        }
                    }
                } footer: {
                    Text(L10n.Thuis.Sessions.footer)
                }
            }
        }
        .overlay {
            if model?.isLoading == true, model?.sessions.isEmpty == true { ProgressView() }
        }
        .navigationTitle(L10n.Thuis.Sessions.title)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await model?.load() }
        .task {
            if model == nil { model = SessionsModel(client: container.client, userID: scope.session.userID) }
            await model?.load()
        }
        .alert(
            toRevoke.map { L10n.Thuis.Sessions.signOutTitle(name: SessionRow.name(of: $0)) } ?? "",
            isPresented: Binding(get: { toRevoke != nil }, set: { if !$0 { toRevoke = nil } }),
            presenting: toRevoke
        ) { session in
            Button(L10n.Thuis.Sessions.signOut, role: .destructive) {
                Task { await model?.revoke(session) }
            }
            Button(L10n.Common.cancel, role: .cancel) {}
        } message: { _ in
            Text(L10n.Thuis.Sessions.signOutBody)
        }
        .accessibilityIdentifier("sessions")
    }
}

private struct SessionRow: View {
    let session: SessionsModel.Session
    let signOut: () -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // Sign out beside the session, or under it at the accessibility text sizes.
        let stacked = typeSize.isAccessibilitySize
        let layout = stacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8)) : AnyLayout(HStackLayout(spacing: 12))
        layout {
            if !stacked {
                Image(systemName: session.kind == .web ? "globe" : "iphone")
                    .foregroundStyle(Color.accentColor)
                    .frame(width: 28)
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(Self.name(of: session))
                if session.current {
                    Text(L10n.Thuis.Sessions.thisPhone)
                        .font(.footnote)
                        .foregroundStyle(Color.accentColor)
                } else if let seen = session.lastSeenAt ?? Optional(session.createdAt) {
                    Text(L10n.Thuis.Sessions.lastUsed(when: seen.formatted(.relative(presentation: .named))))
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            .accessibilityElement(children: .combine)
            if !stacked { Spacer() }
            if !session.current {
                Button(L10n.Thuis.Sessions.signOut, action: signOut)
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .accessibilityLabel(L10n.Thuis.Sessions.signOutTitle(name: Self.name(of: session)))
            }
        }
    }

    static func name(of session: SessionsModel.Session) -> String {
        if let device = session.deviceName, !device.isEmpty { return device }
        return session.kind == .web ? L10n.Thuis.Sessions.browser : L10n.Thuis.Sessions.app
    }
}
