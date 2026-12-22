#if os(iOS)
import InventoryStrings
import LabelEditor
import SwiftUI

/// After Next (label-editor.md, "Print step"): exactly what prints (the server's 812 x 1218 dots),
/// then Print when the return offers it, with the printer's state under it, and Done.
struct LabelPreviewStep: View {
    let flow: LabelImportFlowModel
    let done: () -> Void
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        ScrollView {
            VStack(spacing: 18) {
                picture
                Text(L10n.LabelEditor.Preview.lead)
                    .font(.headline)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("label-preview-lead")
                printStep
            }
            .padding(20)
            .frame(maxWidth: 560)
            .onGeometryChange(for: CGFloat.self) { $0.size.width - 40 } action: { availableWidth = $0 }
            .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .accessibilityIdentifier("label-preview")
        .task {
            while (try? await Task.sleep(for: LabelPrinterCheck.interval)) != nil {
                await flow.refreshPrinterState()
            }
        }
        .alert(question?.title ?? "", isPresented: asking) {
            if question?.printerOff == true {
                Button(L10n.Returns.Print.printAnyway) { Task { await flow.printLabelAnyway() } }
                    .accessibilityIdentifier("label-print-anyway")
            } else {
                Button(L10n.LabelEditor.Print.print) { Task { await flow.printLabelAgain() } }
                    .accessibilityIdentifier("label-print-again")
            }
            Button(L10n.Common.cancel, role: .cancel) { flow.dontPrint() }
        } message: {
            Text(question?.detail ?? "")
        }
    }

    @State private var availableWidth: CGFloat = 306

    /// The label's width on screen: 4 x 6 at most 459 pt tall, narrower on a small screen.
    private var pictureWidth: CGFloat {
        max(120, min(availableWidth, 306))
    }

    @ViewBuilder
    private var picture: some View {
        ZStack {
            Rectangle().fill(.white)
            switch flow.preview {
            case .loading:
                VStack(spacing: 8) {
                    ProgressView().tint(Color(white: 0.3))
                    Text(L10n.LabelEditor.Preview.loading)
                        .font(.footnote)
                        .foregroundStyle(Color(white: 0.3))
                }
                .padding()
            case .ready(let data):
                LabelPreviewPicture(data: data)
            case .failed(let text):
                VStack(spacing: 10) {
                    Text(L10n.LabelEditor.Preview.failed)
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Color(white: 0.15))
                        .multilineTextAlignment(.center)
                    if text != L10n.LabelEditor.Preview.failed {
                        Text(text)
                            .font(.footnote)
                            .foregroundStyle(Color(white: 0.3))
                            .multilineTextAlignment(.center)
                    }
                    Button(L10n.Common.tryAgain) { Task { await flow.loadPreview() } }
                        .buttonStyle(.bordered)
                        .tint(.black)
                }
                .padding()
            }
        }
        .frame(width: pictureWidth, height: pictureWidth * 1.5)
        .clipped()
        .overlay {
            Rectangle().strokeBorder(Color.secondary.opacity(colorScheme == .dark ? 0 : 0.35), lineWidth: 1)
        }
        .shadow(color: .black.opacity(colorScheme == .dark ? 0 : 0.15), radius: 8, y: 3)
        .frame(maxWidth: .infinity)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("label-preview-image")
    }

    @ViewBuilder
    private var printStep: some View {
        VStack(spacing: 12) {
            switch flow.printing {
            case .sent(let message):
                LabelNotice(text: message, systemImage: "checkmark.circle.fill", tint: .green)
                    .accessibilityIdentifier("label-print-sent")
            case .failed(let message):
                LabelNotice(text: message, systemImage: "exclamationmark.circle.fill", tint: .red)
                    .accessibilityIdentifier("label-print-failed")
            case .idle, .sending, .askingOff, .asking:
                EmptyView()
            }
            if flow.offersPrint, !isSent {
                Button {
                    Task { await flow.printLabel() }
                } label: {
                    HStack(spacing: 8) {
                        if flow.printing == .sending { ProgressView() }
                        Text(flow.printing == .sending ? L10n.LabelEditor.Print.sending : L10n.LabelEditor.Print.print)
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(.labelProminent)
                .controlSize(.large)
                .disabled(flow.printing == .sending)
                .accessibilityIdentifier("label-print")
                if let line = flow.statusLine {
                    Label(line, systemImage: "printer")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("label-print-status")
                }
            }
            if isSent || !flow.offersPrint {
                doneButton.buttonStyle(.labelProminent)
            } else {
                doneButton.buttonStyle(.bordered)
            }
            Button(L10n.LabelEditor.Preview.change) { flow.changeFrame() }
                .disabled(flow.printing == .sending)
                .accessibilityIdentifier("label-change-frame")
        }
    }

    private var doneButton: some View {
        Button {
            done()
        } label: {
            Text(L10n.LabelEditor.Print.done)
                .frame(maxWidth: .infinity)
        }
        .controlSize(.large)
        .disabled(flow.printing == .sending)
        .accessibilityIdentifier("label-done")
    }

    private var isSent: Bool {
        if case .sent = flow.printing { true } else { false }
    }

    private var asking: Binding<Bool> {
        // The alert sets this false before its button's action runs, and "Print" starts a task
        // that runs later still: answering "no" here turned every "Print" into a cancel. The
        // buttons answer (an alert has no other way to close).
        Binding(
            get: { question != nil },
            set: { _ in }
        )
    }

    /// "Print anyway?" (the printer is off) or "Print again?" (printed a moment ago).
    private var question: (title: String, detail: String, printerOff: Bool)? {
        switch flow.printing {
        case .askingOff(let question, let detail): (question, detail, true)
        case .asking(let question, let detail): (question, detail, false)
        case .idle, .sending, .sent, .failed: nil
        }
    }
}

/// The 1-bit preview: nearest-neighbour, so each dot stays sharp.
struct LabelPreviewPicture: View {
    let data: Data
    @State private var picture: DecodedPicture?

    var body: some View {
        Group {
            if let picture {
                Image(picture.cgImage, scale: 1, label: Text(L10n.LabelEditor.Preview.image))
                    .resizable()
                    .interpolation(.none)
            } else {
                Color.white
            }
        }
        .task(id: data) {
            picture = await DecodedPicture.decode(data)
        }
    }
}

#endif
