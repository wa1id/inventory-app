#if os(iOS)
import AppCore
import InventoryStrings
import LabelEditor
import SwiftUI
import ThuisAPI

/// The import flow (label-editor.md, "Import"): a file in; the space when there is a choice; the
/// upload; the editor; the 1-bit preview; **Print**; Done, which reports the return's id (nil when
/// nothing was imported). Put it in a `NavigationStack`; the hosts (the app's sheet, the share
/// extension) do.
public struct LabelImportFlow: View {
    let flow: LabelImportFlowModel
    /// Back to the sources after a file problem ("Choose another file"); nil hides it (the share
    /// extension has no other file).
    let chooseAnother: (() -> Void)?
    let finished: (String?) -> Void
    @State private var confirmsLeaving = false

    public init(flow: LabelImportFlowModel, chooseAnother: (() -> Void)? = nil, finished: @escaping (String?) -> Void) {
        self.flow = flow
        self.chooseAnother = chooseAnother
        self.finished = finished
    }

    public var body: some View {
        content
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { toolbar }
            .interactiveDismissDisabled(flow.step == .editing || flow.step == .uploading || flow.printing == .sending)
            .confirmationDialog(L10n.LabelEditor.Editor.discardTitle, isPresented: $confirmsLeaving, titleVisibility: .visible) {
                Button(L10n.LabelEditor.Editor.discard, role: .destructive) { finished(flow.finish()) }
                    .accessibilityIdentifier("label-editor-discard")
                Button(L10n.LabelEditor.Editor.keepEditing, role: .cancel) {}
            }
            .task { await flow.begin() }
    }

    @ViewBuilder
    private var content: some View {
        switch flow.step {
        case .preparing, .uploading:
            LabelBusyView(text: L10n.LabelEditor.Upload.uploading)
        case .choosingSpace(let spaces):
            LabelSpacePicker(spaces: spaces) { id in Task { await flow.choose(spaceID: id) } }
        case .noSpace:
            LabelProblemView(text: L10n.LabelEditor.Space.none, systemImage: "lock") {
                Button(L10n.Common.close) { finished(flow.finish()) }
                    .buttonStyle(.borderedProminent)
            }
        case .failed(let text, let isFileProblem):
            LabelProblemView(text: text, systemImage: isFileProblem ? "doc.badge.ellipsis" : "wifi.exclamationmark") {
                if isFileProblem {
                    if let chooseAnother {
                        Button(L10n.LabelEditor.Upload.chooseAnother) {
                            _ = flow.finish()
                            chooseAnother()
                        }
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("label-choose-another")
                    }
                } else {
                    Button(L10n.Common.tryAgain) { Task { await flow.retry() } }
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("label-retry")
                }
            }
        case .editing:
            if let editor = flow.editor {
                LabelEditorView(model: editor, notice: flow.notice)
            }
        case .preview:
            LabelPreviewStep(flow: flow) { finished(flow.finish()) }
        }
    }

    private var title: String {
        switch flow.step {
        case .editing: return L10n.LabelEditor.Editor.title
        case .preview: return L10n.LabelEditor.Preview.title
        default:
            if case .label = flow.start { return L10n.LabelEditor.Editor.title }
            return L10n.LabelEditor.title
        }
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        switch flow.step {
        case .editing:
            ToolbarItem(placement: .cancellationAction) {
                Button(L10n.Common.cancel) {
                    if flow.editor?.isDirty == true { confirmsLeaving = true } else { finished(flow.finish()) }
                }
                .accessibilityIdentifier("label-cancel")
            }
            ToolbarItem(placement: .confirmationAction) {
                if flow.editor?.isSaving == true {
                    ProgressView()
                        .accessibilityLabel(L10n.LabelEditor.Editor.saving)
                } else {
                    Button(L10n.LabelEditor.Editor.next) { Task { await flow.next() } }
                        .disabled(flow.editor?.phase != .ready)
                        .accessibilityIdentifier("label-next")
                }
            }
        case .preview:
            ToolbarItem(placement: .confirmationAction) {
                Button(L10n.LabelEditor.Print.done) { finished(flow.finish()) }
                    .disabled(flow.printing == .sending)
                    .accessibilityIdentifier("label-done-toolbar")
            }
        case .uploading:
            ToolbarItem(placement: .cancellationAction) { EmptyView() }
        case .preparing, .choosingSpace, .noSpace, .failed:
            ToolbarItem(placement: .cancellationAction) {
                Button(L10n.Common.cancel) { finished(flow.finish()) }
                    .accessibilityIdentifier("label-cancel")
            }
        }
    }
}

/// "Where does this return go?" (core.md, "Where new things go"): the spaces they may add returns
/// in, personal first; the choice is remembered.
struct LabelSpacePicker: View {
    let spaces: [Components.Schemas.MeSpace]
    let choose: (String) -> Void

    var body: some View {
        List {
            Section {
                ForEach(spaces, id: \.id) { space in
                    Button {
                        choose(space.id)
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: space.kind == .personal ? "person.crop.circle" : "house")
                                .font(.title3)
                                .foregroundStyle(.tint)
                                .frame(minWidth: 30)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(space.name)
                                    .foregroundStyle(.primary)
                                Text(space.kind == .personal ? L10n.LabelEditor.Space.personal : L10n.LabelEditor.Space.shared)
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 0)
                            Image(systemName: "chevron.right")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(.tertiary)
                                .accessibilityHidden(true)
                        }
                        .contentShape(Rectangle())
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("label-space-\(space.id)")
                }
            } header: {
                Text(L10n.LabelEditor.Space.title)
                    .font(.headline)
                    .foregroundStyle(.primary)
                    .textCase(nil)
                    .accessibilityAddTraits(.isHeader)
            } footer: {
                Text(L10n.LabelEditor.Space.hint)
            }
        }
        .accessibilityIdentifier("label-space-picker")
    }
}

/// The editor for a label that exists ("Edit label" on the case screen): the frame, the preview,
/// and Print when a printer is given; Done returns to the case.
public struct LabelCropEditor: View {
    @State private var flow: LabelImportFlowModel
    let finished: (String?) -> Void

    public init(labelID: String, context: LabelEditorContext, printer: (any LabelPrinting)? = nil, finished: @escaping (String?) -> Void) {
        _flow = State(initialValue: LabelImportFlowModel(start: .label(id: labelID), context: context, printer: printer))
        self.finished = finished
    }

    public var body: some View {
        LabelImportFlow(flow: flow, finished: finished)
    }
}
#endif
