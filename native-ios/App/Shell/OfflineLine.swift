import SwiftUI
import InventoryStrings

/// "You're offline. Showing what's on this phone." at the top of every screen while Thuis cannot
/// be reached (docs/thuis/cache-and-sync.md, "Offline"): one quiet line, no button (the app
/// retries on its own when the path comes back). Announced once by VoiceOver when it appears.
/// Build 18's household connection banner ("Reconnecting to the home server…") went with the
/// household.
struct OfflineLine: View {
    var body: some View {
        Label {
            Text(L10n.Thuis.offline)
        } icon: {
            Image(systemName: "wifi.slash")
        }
        .font(.footnote)
        .foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(.bar)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("offline-line")
        .onAppear { AccessibilityNotification.Announcement(L10n.Thuis.offline).post() }
    }
}

#Preview("Thuis offline line") {
    VStack {
        OfflineLine()
        Spacer()
    }
}
