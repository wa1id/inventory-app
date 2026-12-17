import AppCore
import SwiftUI

/// A problem line in a sheet, announced when it appears.
struct ReturnsSheetProblem: View {
    let text: String

    var body: some View {
        Section {
            Label(text, systemImage: "exclamationmark.circle.fill")
                .foregroundStyle(DesignColor.signal)
                .accessibilityIdentifier("returns-sheet-problem")
                .onAppear { AccessibilityNotification.Announcement(text).post() }
        }
    }
}
