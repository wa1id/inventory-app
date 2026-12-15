import SwiftUI

/// A labelled fact on the item screen: "Category" over "Tools" (RN `FactRow`).
struct FactRow<Content: View>: View {
    let label: String
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: label)
                .textRole(.factLabel)
                .foregroundStyle(.secondary)
            content
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

extension FactRow where Content == Text {
    /// A plain-text fact; notes keep their line breaks and can be selected.
    init(label: String, text: String) {
        self.label = label
        self.content = Text(verbatim: text)
    }
}

extension FactRow where Content == AnyView {
    /// A plain-text fact that can be selected and copied, as RN's `selectable` body text (notes).
    init(label: String, selectableText text: String) {
        self.label = label
        self.content = AnyView(Text(verbatim: text).textSelection(.enabled))
    }
}

#Preview("Fact") {
    Form {
        FactRow(label: "Category", text: "Tools")
    }
}
