import AppCore
import InventoryStrings
import SwiftUI

/// Home (core.md, "Tab bar"): one card per module with `home_card`, then the notifications with
/// the app's own text for each kind. Tapping one opens it where it belongs (core.md,
/// "Notifications").
struct ThuisHomeScreen: View {
    @Environment(SignedInScope.self) private var scope
    @Environment(ThuisContainer.self) private var container

    var body: some View {
        let notifications = scope.notifications
        ScreenFrame(.tabRoot) {
            List {
                ForEach(cards, id: \.key) { card in
                    Section {
                        card.view
                    }
                }
                Section {
                    if notifications.loadFailed {
                        Label(L10n.Thuis.Home.notificationsFailed, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.secondary)
                    }
                    if notifications.items.isEmpty, !notifications.loadFailed {
                        Text(L10n.Thuis.Home.noNotifications)
                            .foregroundStyle(.secondary)
                            .accessibilityIdentifier("notifications-empty")
                    }
                    ForEach(notifications.items) { item in
                        Button {
                            container.router.openNotification(item)
                        } label: {
                            NotificationRow(item: item)
                        }
                        .buttonStyle(.plain)
                    }
                } header: {
                    NotificationsHeader(unread: notifications.unread) {
                        Task { await notifications.markAllRead() }
                    }
                }
            }
            .refreshable {
                async let me: Void = scope.account.refreshMe()
                await notifications.load()
                await me
            }
        }
        .navigationTitle(L10n.Thuis.Home.title)
        .toolbar { ThuisShellToolbar() }
        .onAppear {
            notifications.isVisible = true
            Task { await notifications.load() }
        }
        .onDisappear { notifications.isVisible = false }
        .accessibilityIdentifier("thuis-home")
    }

    /// The modules' cards, in the server's order.
    private var cards: [(key: ThuisModuleKey, view: AnyView)] {
        scope.tabs.compactMap { tab in
            guard tab.module.homeCard, let card = tab.views.homeCard() else { return nil }
            return (tab.module.key, card)
        }
    }
}

/// One notification: the unread dot, the app's title and body, and when.
private struct NotificationRow: View {
    let item: ThuisNotification

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Circle()
                .fill(item.isUnread ? Color.accentColor : Color.clear)
                .frame(width: 8, height: 8)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(item.title)
                    .font(.body.weight(item.isUnread ? .semibold : .regular))
                    .foregroundStyle(.primary)
                if !item.body.isEmpty {
                    Text(item.body)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                Text(item.createdAt, format: .relative(presentation: .named))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityValue(item.isUnread ? L10n.Thuis.Home.unread : "")
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("notification-\(item.kind)")
    }
}

/// "Notifications" with "Mark all as read" beside it, or under it at the accessibility text sizes
/// (side by side they would break words).
private struct NotificationsHeader: View {
    let unread: Int
    let markAllRead: () -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let stacked = typeSize.isAccessibilitySize
        let layout = stacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout())
        layout {
            Text(L10n.Thuis.Home.notifications)
            if !stacked { Spacer() }
            if unread > 0 {
                Button(L10n.Thuis.Home.markAllRead, action: markAllRead)
                    .font(.subheadline)
                    .textCase(nil)
                    .accessibilityIdentifier("notifications-mark-all")
            }
        }
    }
}
