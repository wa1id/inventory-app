import InventoryStrings
import SwiftUI

/// Account > Privacy: what Thuis keeps and where, in plain words (core.md, "Account").
struct ThuisPrivacyScreen: View {
    var body: some View {
        List {
            Section {
                Text(L10n.Thuis.Privacy.intro)
                    .foregroundStyle(.secondary)
            }
            paragraph(L10n.Thuis.Privacy.homeTitle, L10n.Thuis.Privacy.homeBody, symbol: "house")
            paragraph(L10n.Thuis.Privacy.phoneTitle, L10n.Thuis.Privacy.phoneBody, symbol: "iphone")
            paragraph(L10n.Thuis.Privacy.labelsTitle, L10n.Thuis.Privacy.labelsBody, symbol: "shippingbox.and.arrow.backward")
            paragraph(L10n.Thuis.Privacy.photosTitle, L10n.Thuis.Privacy.photosBody, symbol: "camera")
            paragraph(L10n.Thuis.Privacy.trackingTitle, L10n.Thuis.Privacy.trackingBody, symbol: "eye.slash")
        }
        .navigationTitle(L10n.Thuis.Privacy.title)
        .navigationBarTitleDisplayMode(.inline)
        .accessibilityIdentifier("privacy")
    }

    private func paragraph(_ title: String, _ body: String, symbol: String) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 6) {
                Label(title, systemImage: symbol)
                    .font(.headline)
                    .accessibilityAddTraits(.isHeader)
                Text(body)
                    .foregroundStyle(.secondary)
            }
            .padding(.vertical, 4)
        }
    }
}
