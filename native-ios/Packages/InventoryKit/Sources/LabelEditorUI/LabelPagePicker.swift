#if os(iOS)
import InventoryStrings
import LabelEditor
import SwiftUI

/// The page strip of a label with several pages (label-editor.md, "Pages"): choosing a page puts
/// the frame on it and fits it there.
public struct LabelPagePicker: View {
    let model: LabelEditorModel
    @Environment(\.displayScale) private var displayScale

    public init(model: LabelEditorModel) {
        self.model = model
    }

    public var body: some View {
        let pages = model.pages
        ScrollView(.horizontal) {
            HStack(spacing: 10) {
                ForEach(pages, id: \.index) { page in
                    let index = Int(page.index)
                    let selected = index == model.crop.pageIndex
                    Button {
                        Task { await model.selectPage(index) }
                    } label: {
                        VStack(spacing: 6) {
                            LabelPageThumbnail(model: model, pageIndex: index, aspect: page.height > 0 ? page.width / page.height : 0.7)
                                .frame(height: 76)
                                .overlay {
                                    RoundedRectangle(cornerRadius: 4)
                                        .strokeBorder(selected ? Color.accentColor : Color.secondary.opacity(0.4), lineWidth: selected ? 3 : 1)
                                }
                            Text(L10n.LabelEditor.Editor.page(page: "\(index + 1)", pages: "\(pages.count)"))
                                .font(.caption)
                                .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                        }
                    }
                    .buttonStyle(.plain)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(L10n.LabelEditor.Editor.page(page: "\(index + 1)", pages: "\(pages.count)"))
                    .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
                    .accessibilityIdentifier("label-editor-page-\(index)")
                    .disabled(model.isSaving)
                }
            }
            .padding(.vertical, 2)
        }
        .scrollIndicators(.hidden)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(L10n.LabelEditor.Editor.pages)
    }
}

/// A small picture of one page (128 px from the server).
struct LabelPageThumbnail: View {
    let model: LabelEditorModel
    let pageIndex: Int
    let aspect: Double
    @State private var picture: DecodedPicture?

    var body: some View {
        ZStack {
            Rectangle().fill(.white)
            if let picture {
                Image(decorative: picture.cgImage, scale: 1)
                    .resizable()
            }
        }
        .aspectRatio(max(aspect, 0.2), contentMode: .fit)
        .clipShape(.rect(cornerRadius: 4))
        .task(id: pageIndex) {
            guard picture == nil, let data = try? await model.pagePicture(pageIndex: pageIndex, pixels: 192) else { return }
            picture = await DecodedPicture.decode(data, maxPixels: 192)
        }
    }
}
#endif
