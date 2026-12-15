#if os(iOS)
import InventoryStrings
import LabelEditor
import SwiftUI
import UIKit

/// The crop editor's screen content (label-editor.md, "The editor"): the page and its frame, Fit,
/// Actual size, Rotate, the print size and its warnings, the pages, the "Remember" switch. The
/// host puts Next in its toolbar (``LabelImportFlow``, ``LabelCropEditor``).
struct LabelEditorView: View {
    let model: LabelEditorModel
    /// A line above the page ("This file was uploaded before...").
    var notice: String?
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.verticalSizeClass) private var verticalSizeClass

    var body: some View {
        switch model.phase {
        case .loading:
            LabelBusyView(text: L10n.LabelEditor.Editor.loadingPage)
        case .failed(let text):
            LabelProblemView(text: text, systemImage: "exclamationmark.triangle") {
                Button(L10n.Common.tryAgain) { Task { await model.load() } }
                    .buttonStyle(.labelProminent)
                    .accessibilityIdentifier("label-editor-retry")
            }
        case .ready:
            ready
        }
    }

    private var ready: some View {
        GeometryReader { proxy in
            let sideBySide = verticalSizeClass == .compact || (proxy.size.width > proxy.size.height * 1.2 && proxy.size.width > 700)
            let layout = sideBySide ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
            layout {
                LabelPageCanvas(model: model)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .frame(height: sideBySide ? nil : proxy.size.height * canvasShare)
                Divider()
                ScrollView {
                    LabelEditorControls(model: model, notice: notice)
                        .padding(16)
                        .frame(maxWidth: 640)
                        .frame(maxWidth: .infinity)
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(width: sideBySide ? min(max(proxy.size.width * 0.4, 300), 420) : nil)
                .frame(maxHeight: .infinity)
                .background(Color(.systemBackground))
            }
        }
        .accessibilityIdentifier("label-editor")
    }

    /// The page's share of the height: less at the largest text sizes, so the controls stay
    /// reachable (they scroll below it).
    private var canvasShare: CGFloat {
        dynamicTypeSize.isAccessibilitySize ? 0.42 : 0.55
    }
}

/// Everything under the page.
struct LabelEditorControls: View {
    @Bindable var model: LabelEditorModel
    var notice: String?
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let notice {
                LabelNotice(text: notice, systemImage: "doc.on.doc", tint: .blue)
                    .accessibilityIdentifier("label-editor-notice")
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(L10n.LabelEditor.Editor.lead)
                    .font(.subheadline)
                    .fixedSize(horizontal: false, vertical: true)
                Text(L10n.LabelEditor.Editor.help)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            buttons
            scale
            if let hint = model.hint {
                Label(hint, systemImage: "viewfinder")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("label-editor-hint")
            }
            ForEach(model.warnings.filter { $0 != .smallerThanActualSize && $0 != .lowResolution }, id: \.self) { warning in
                LabelNotice(text: LabelEditorModel.text(for: warning), systemImage: "exclamationmark.triangle.fill", tint: .orange)
            }
            if model.pages.count > 1 {
                LabelPagePicker(model: model)
            }
            remember
            if let message = model.message {
                LabelNotice(text: message, systemImage: "exclamationmark.circle.fill", tint: .red)
                    .accessibilityIdentifier("label-editor-message")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var buttons: some View {
        let layout = dynamicTypeSize.isAccessibilitySize ? AnyLayout(VStackLayout(spacing: 8)) : AnyLayout(HStackLayout(spacing: 8))
        return layout {
            Button {
                Task { await model.fit() }
            } label: {
                Label(L10n.LabelEditor.Editor.fit, systemImage: "viewfinder")
                    .frame(maxWidth: .infinity)
            }
            .accessibilityIdentifier("label-editor-fit")
            Button {
                model.actualSize()
            } label: {
                Label(L10n.LabelEditor.Editor.actualSize, systemImage: "1.square")
                    .frame(maxWidth: .infinity)
            }
            .accessibilityIdentifier("label-editor-actual-size")
            Button {
                model.rotate()
            } label: {
                Label(L10n.LabelEditor.Editor.rotate, systemImage: "rotate.right")
                    .frame(maxWidth: .infinity)
            }
            .accessibilityIdentifier("label-editor-rotate")
        }
        .buttonStyle(.bordered)
        .labelStyle(LabelEditorButtonLabelStyle())
        .disabled(model.isSaving)
        .overlay(alignment: .center) {
            if model.isFitting { ProgressView().allowsHitTesting(false) }
        }
    }

    /// "Print size 96 %", in the warning colour with its warning when it is one, and a step
    /// smaller or larger.
    private var scale: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 12) {
                Text(L10n.LabelEditor.Editor.printSize(percent: "\(model.scalePercent)"))
                    .font(.body.monospacedDigit().weight(.semibold))
                    .foregroundStyle(model.scaleWarns ? LabelEditorColor.warning : Color.primary)
                    .accessibilityIdentifier("label-editor-scale")
                Spacer(minLength: 0)
                Button {
                    model.scale(by: 1.05)
                } label: {
                    Image(systemName: "minus")
                        .frame(minWidth: 28, minHeight: 28)
                }
                .accessibilityLabel(L10n.LabelEditor.Editor.printSmaller)
                .accessibilityIdentifier("label-editor-smaller")
                Button {
                    model.scale(by: 1 / 1.05)
                } label: {
                    Image(systemName: "plus")
                        .frame(minWidth: 28, minHeight: 28)
                }
                .accessibilityLabel(L10n.LabelEditor.Editor.printLarger)
                .accessibilityIdentifier("label-editor-larger")
            }
            .buttonStyle(.bordered)
            .buttonBorderShape(.circle)
            ForEach(model.warnings.filter { $0 == .smallerThanActualSize || $0 == .lowResolution }, id: \.self) { warning in
                Label(LabelEditorModel.text(for: warning), systemImage: "exclamationmark.triangle.fill")
                    .font(.footnote)
                    .foregroundStyle(LabelEditorColor.warning)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("label-editor-scale-warning")
            }
        }
    }

    @ViewBuilder
    private var remember: some View {
        if let title = model.rememberTitle {
            VStack(alignment: .leading, spacing: 4) {
                Toggle(isOn: $model.remembers) {
                    Text(title)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityIdentifier("label-editor-remember")
                Text(model.rememberHint)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(12)
            .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 12))
        } else {
            Text(model.rememberHint)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("label-editor-remember-needs-shop")
        }
    }
}

/// The editor's colours.
enum LabelEditorColor {
    /// A warning in words ("Smaller than actual size. The barcode may not scan."): a dark orange
    /// that reads at over 4.5:1 on the light backgrounds (5.8:1 on white; the system orange is
    /// about 2.2:1), a light one on the dark background. Returns' warning words use the same two.
    static let warning = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 1.0, green: 0.74, blue: 0.33, alpha: 1)
            : UIColor(red: 0.6, green: 0.33, blue: 0.0, alpha: 1)
    })
}

/// Icon over the word, so three buttons fit side by side at large sizes.
struct LabelEditorButtonLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        VStack(spacing: 4) {
            configuration.icon.font(.title3)
            configuration.title
                .font(.footnote.weight(.medium))
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, 4)
    }
}

/// A short message with an icon, tinted.
struct LabelNotice: View {
    let text: String
    let systemImage: String
    let tint: Color

    var body: some View {
        Label {
            Text(text)
                .fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: systemImage).foregroundStyle(tint)
        }
        .font(.callout)
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(tint.opacity(0.12), in: .rect(cornerRadius: 12))
        .accessibilityElement(children: .combine)
    }
}

/// Waiting, with what for.
struct LabelBusyView: View {
    let text: String

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                VStack(spacing: 14) {
                    ProgressView()
                        .controlSize(.large)
                    Text(text)
                        .font(.headline)
                        .multilineTextAlignment(.center)
                }
                .padding(32)
                .frame(maxWidth: .infinity, minHeight: proxy.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("label-busy")
    }
}

/// Something went wrong, with what to do.
struct LabelProblemView<Actions: View>: View {
    let text: String
    let systemImage: String
    @ViewBuilder let actions: Actions

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                content
                    .frame(maxWidth: .infinity, minHeight: proxy.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .accessibilityIdentifier("label-problem")
    }

    private var content: some View {
            VStack(spacing: 18) {
                Image(systemName: systemImage)
                    .font(.largeTitle)
                    .foregroundStyle(.orange)
                    .accessibilityHidden(true)
                Text(text)
                    .font(.headline)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("label-problem-text")
                VStack(spacing: 10) {
                    actions
                }
                .controlSize(.large)
            }
            .padding(28)
            .frame(maxWidth: 520)
    }
}

/// `.borderedProminent` with its words in the background colour: the app's tint is near black in
/// light mode and near white in dark mode, where the stock white words would not read.
public struct LabelProminentButtonStyle: PrimitiveButtonStyle {
    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        Button(role: configuration.role, action: configuration.trigger) {
            configuration.label
                .foregroundStyle(Color(.systemBackground))
                .tint(Color(.systemBackground))
        }
        .buttonStyle(.borderedProminent)
    }
}

public extension PrimitiveButtonStyle where Self == LabelProminentButtonStyle {
    /// See ``LabelProminentButtonStyle``.
    static var labelProminent: LabelProminentButtonStyle { LabelProminentButtonStyle() }
}
#endif
