import AppCore
import InventoryStrings
import LabelEditor
import LabelEditorUI
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// The app's host for the label import (label-editor.md, "Import"): where the label comes from
/// (Files, Photos, the camera, Paste), or the file opened in Thuis or dropped on the Returns list,
/// then ``LabelImportFlow``. Present it as a sheet; it brings its own navigation. Returns calls it
/// for "Import a label", "Add a new label" and `importLabel(_:finished:)`; `finished` gets the
/// return's id (nil when nothing was imported).
struct LabelImportScreen: View {
    enum Start: Hashable {
        /// Ask where the label comes from.
        case choose
        /// A file opened in Thuis or dropped on the Returns list. A copy in `Documents/Inbox`
        /// ("Open in Thuis") is deleted once uploaded or cancelled; nothing else is.
        case file(URL)
    }

    let context: LabelEditorContext
    let target: LabelImportFlowModel.Target
    let printer: (any LabelPrinting)?
    let finished: (String?) -> Void
    @State private var flow: LabelImportFlowModel?

    init(
        start: Start = .choose,
        target: LabelImportFlowModel.Target = .newCase(title: nil),
        context: LabelEditorContext,
        printer: (any LabelPrinting)?,
        finished: @escaping (String?) -> Void
    ) {
        self.context = context
        self.target = target
        self.printer = printer
        self.finished = finished
        if case .file(let url) = start {
            let start = LabelImportFlowModel.Start.file(url, isInboxCopy: LabelInbox().holds(url))
            _flow = State(initialValue: LabelImportFlowModel(start: start, target: target, context: context, printer: printer))
        }
    }

    var body: some View {
        NavigationStack {
            if let flow {
                LabelImportFlow(flow: flow, chooseAnother: { self.flow = nil }, finished: finished)
                    .id(ObjectIdentifier(flow))
            } else {
                LabelSourcesView(start: start, cancel: { finished(nil) })
            }
        }
        .accessibilityIdentifier("screen-label-import")
    }

    private func start(_ start: LabelImportFlowModel.Start) {
        flow = LabelImportFlowModel(start: start, target: target, context: context, printer: printer)
    }
}

/// Where the label comes from: Files, Photos, the camera (a paper label), or Paste (a PDF or a
/// picture copied in Mail).
struct LabelSourcesView: View {
    let start: (LabelImportFlowModel.Start) -> Void
    let cancel: () -> Void
    @State private var importsFile = false
    @State private var photo: PhotosPickerItem?
    @State private var takesPhoto = false
    @State private var problem: String?
    @State private var isLoading = false

    /// What the document picker offers: PDFs and pictures (HEIC is made into a JPEG).
    static let fileTypes: [UTType] = [.pdf, .png, .jpeg, .heic, .image]

    var body: some View {
        List {
            Section {
                Text(L10n.LabelEditor.Sources.lead)
                    .foregroundStyle(.secondary)
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets(top: 4, leading: 4, bottom: 8, trailing: 4))
            }
            Section {
                Button {
                    importsFile = true
                } label: {
                    Label(L10n.LabelEditor.Sources.files, systemImage: "folder")
                }
                .accessibilityIdentifier("label-source-files")
                PhotosPicker(selection: $photo, matching: .images, preferredItemEncoding: .current) {
                    Label(L10n.LabelEditor.Sources.photos, systemImage: "photo.on.rectangle")
                }
                .accessibilityIdentifier("label-source-photos")
                if LabelCameraPicker.isAvailable {
                    Button {
                        takesPhoto = true
                    } label: {
                        Label(L10n.LabelEditor.Sources.camera, systemImage: "camera")
                    }
                    .accessibilityIdentifier("label-source-camera")
                }
            }
            Section {
                PasteButton(supportedContentTypes: [.pdf, .image]) { providers in
                    Task { await paste(providers) }
                }
                .labelStyle(.titleAndIcon)
                .buttonBorderShape(.capsule)
                .accessibilityIdentifier("label-source-paste")
            } footer: {
                Text(L10n.LabelEditor.Sources.pasteHint)
            }
            if let problem {
                Section {
                    Label(problem, systemImage: "exclamationmark.circle.fill")
                        .foregroundStyle(.red)
                        .accessibilityIdentifier("label-source-problem")
                }
            }
        }
        .disabled(isLoading)
        .overlay { if isLoading { ProgressView().controlSize(.large) } }
        .navigationTitle(L10n.LabelEditor.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button(L10n.Common.cancel, action: cancel)
                    .accessibilityIdentifier("label-cancel")
            }
        }
        .fileImporter(isPresented: $importsFile, allowedContentTypes: Self.fileTypes, allowsMultipleSelection: false) { result in
            switch result {
            case .success(let urls):
                if let url = urls.first { start(.file(url, isInboxCopy: false)) }
            case .failure:
                problem = L10n.LabelEditor.Problems.fileUnreadable
            }
        }
        .onChange(of: photo) { _, item in
            guard let item else { return }
            photo = nil
            Task { await load(item) }
        }
        .fullScreenCover(isPresented: $takesPhoto) {
            LabelCameraPicker { data in
                takesPhoto = false
                if let data { start(.data(data, fileName: "\(L10n.LabelEditor.Sources.photoFileName).jpg")) }
            }
            .ignoresSafeArea()
        }
    }

    /// A photo from the library, as stored (HEIC is made into a JPEG by the flow).
    private func load(_ item: PhotosPickerItem) async {
        isLoading = true
        defer { isLoading = false }
        if let data = try? await item.loadTransferable(type: Data.self), !data.isEmpty {
            problem = nil
            start(.data(data, fileName: L10n.LabelEditor.Sources.photoFileName))
        } else {
            problem = L10n.LabelEditor.Problems.fileUnreadable
        }
    }

    /// The first PDF or picture on the clipboard.
    private func paste(_ providers: [NSItemProvider]) async {
        isLoading = true
        defer { isLoading = false }
        for provider in providers {
            guard let type = LabelPaste.type(of: provider), let data = await LabelPaste.data(from: provider, type: type) else { continue }
            problem = nil
            let name = provider.suggestedName ?? L10n.LabelEditor.Sources.pastedFileName
            start(.data(data, fileName: name))
            return
        }
        problem = L10n.LabelEditor.Sources.pasteNothing
    }
}

/// Reading a PDF or a picture out of an item provider (Paste, and the share extension's own
/// copy of this in ShareExtension/).
@MainActor
enum LabelPaste {
    /// The provider's PDF, else its first picture type.
    static func type(of provider: NSItemProvider) -> UTType? {
        let types = provider.registeredContentTypes
        return types.first { $0.conforms(to: .pdf) } ?? types.first { $0.conforms(to: .image) }
    }

    static func data(from provider: NSItemProvider, type: UTType) async -> Data? {
        await withCheckedContinuation { continuation in
            _ = provider.loadDataRepresentation(for: type) { data, _ in
                continuation.resume(returning: data)
            }
        }
    }
}
