import SwiftUI
import InventoryAppModels
import InventoryStrings

/// "Reconnecting to the home server…", at the top of every screen once household requests have
/// failed for 2.5 s, gone as soon as one succeeds (RN ConnectionBanner.tsx; 04 §9.6, 09 §7.5).
/// Shown only while `offline`: nothing for brief blips, nothing when the phone is not in a
/// household. It never announces itself: `ConnectionModel` announces the change once, where every
/// screen's banner would talk over the others.
struct ConnectionBanner: View {
    let state: ConnectionState
    let retry: () -> Void

    var body: some View {
        if state == .offline {
            // RN: a warning `Banner` with the cloud-off icon and Retry, `live="off"`.
            BannerView(
                tone: .warning,
                glyph: .cloudOff,
                message: L10n.Connection.reconnecting,
                primary: BannerAction(label: L10n.Connection.retry, action: retry),
                live: .off,
                identifier: "banner-connection"
            )
            // Pinned above the content, outside any scroll view: past RN's `meta` cap (maxScale
            // 2.0, AX1; 08 §6) it would take half the screen at the largest sizes.
            .dynamicTypeSize(...DynamicTypeSize.accessibility1)
            .padding(.horizontal, 16)
            .padding(.top, 8)
            .padding(.bottom, 4)
        }
    }
}

/// "You're offline. Showing what's on this phone." at the top of every screen while Thuis cannot
/// be reached (docs/thuis/cache-and-sync.md, "Offline"): one quiet line, no button (the app
/// retries on its own when the path comes back). Announced once by VoiceOver when it appears.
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

#Preview("Offline") {
    VStack {
        ConnectionBanner(state: .offline, retry: {})
        Spacer()
    }
}

#Preview("Online (nothing)") {
    ConnectionBanner(state: .online, retry: {})
}
