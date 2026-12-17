#if DEBUG
// DEBUG only: the label import in each of its states, for screenshots and the UI tests, without
// returns' screens (`-gallery labelImport -galleryPage <n>`, docs/CONVENTIONS.md). Against the
// shared dev server with `-thuisOrigin <url> -thuisDevSession <token>` (each PDF page uploads a
// new copy of the fixture, so it is a new return; a print lands in ~/thuis-dev/prints/), else
// against the demo answers (LabelImportDemoResponder).
import AppCore
import InventoryStrings
import LabelEditor
import LabelEditorUI
import SwiftUI
import ThuisAPI

/// The pages: 0 where the label comes from; 1 a PDF in the editor; 2 a picture (low resolution,
/// no saved position); 3 a two-page PDF imported before; 4 the preview with Print; 5 the space question;
/// 6 a file Thuis can't use; 7 printed (sends a print).
struct LabelImportGallery: View {
    let page: Int
    @State private var setup: LabelImportGallerySetup?
    @State private var failed = false
    @State private var closed = false

    var body: some View {
        Group {
            if closed {
                ContentUnavailableView("Closed", systemImage: "checkmark")
            } else if let setup {
                content(setup)
            } else if failed {
                ContentUnavailableView("The dev server did not answer /me", systemImage: "wifi.exclamationmark")
            } else {
                ProgressView()
            }
        }
        .task {
            if let ready = await LabelImportGallerySetup.make(rememberSpace: page != 5) { setup = ready } else { failed = true }
        }
    }

    @ViewBuilder
    private func content(_ setup: LabelImportGallerySetup) -> some View {
        switch page {
        case 0:
            LabelImportScreen(context: setup.context, printer: setup.printer) { _ in closed = true }
        default:
            LabelImportGalleryFlow(page: page, setup: setup) { closed = true }
        }
    }
}

/// One flow, driven to the page's state.
private struct LabelImportGalleryFlow: View {
    let page: Int
    let setup: LabelImportGallerySetup
    let close: () -> Void
    @State private var flow: LabelImportFlowModel

    init(page: Int, setup: LabelImportGallerySetup, close: @escaping () -> Void) {
        self.page = page
        self.setup = setup
        self.close = close
        _flow = State(initialValue: LabelImportFlowModel(start: setup.start(for: page), context: setup.context, printer: setup.printer))
    }

    var body: some View {
        NavigationStack {
            LabelImportFlow(flow: flow, chooseAnother: close) { _ in close() }
        }
        .task {
            await flow.begin()
            guard page == 4 || page == 7 else { return }
            let deadline = ContinuousClock.now.advanced(by: .seconds(30))
            while flow.step != .editing, ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(100)) }
            await flow.next()
            if page == 7 { await flow.printLabel() }
        }
    }
}

/// The client, the person and the printer of the gallery.
@MainActor
struct LabelImportGallerySetup {
    let context: LabelEditorContext
    let printer: any LabelPrinting
    let live: Bool

    static func make(rememberSpace: Bool) async -> LabelImportGallerySetup? {
        let language = Bundle.main.preferredLocalizations.first == "nl" ? "nl" : "en"
        let token = UserDefaults.standard.string(forKey: "thuisDevSession") ?? ""
        let live = !token.isEmpty && ThuisDevLaunch.origin != nil
        let config = ThuisConfig(origin: ThuisDevLaunch.origin ?? ThuisConfig.productionOrigin, deviceName: "Simulator", language: language)
        let session = LabelImportGalleryToken(token: live ? token : "thuis_s_demo")
        let client = live
            ? ThuisClientFactory.make(config: config, session: session, appVersion: "gallery")
            : ThuisClientFactory.make(config: config, session: session, appVersion: "gallery", transport: DemoTransport(responders: [CoreDemoResponder(), LabelImportDemoResponder()]))
        guard let me = try? await client.meGet().value({ try $0.ok.body.json }) else { return nil }
        let defaults = UserDefaults(suiteName: "thuis.labelImport.gallery") ?? .standard
        defaults.removePersistentDomain(forName: "thuis.labelImport.gallery")
        if rememberSpace, let personal = me.personalSpace {
            LabelSpaceMemory(defaults: defaults).remember(personal.id, userID: me.user.id)
        }
        let texts = ProblemTexts.thuis(language: language)
        let context = LabelEditorContext(client: client, problemTexts: texts, account: LabelImportAccount(me: me, client: client), defaults: defaults)
        return LabelImportGallerySetup(context: context, printer: LabelEditorDevPrinter(client: client, texts: texts, language: language), live: live)
    }

    /// The file of each page.
    func start(for page: Int) -> LabelImportFlowModel.Start {
        switch page {
        case 2:
            return .data(Self.file("labelimport-page-picture", "png"), fileName: "Screenshot 2026-12-14 at 21.04.png")
        case 3:
            return .data(Self.file("labelimport-return-label-2-pages", "pdf"), fileName: "return-label-2-pages.pdf")
        case 6:
            return .data(Data("Order 1234: please return within 30 days.\n".utf8), fileName: "notes.txt")
        default:
            var pdf = Self.file("labelimport-return-label-a4", "pdf")
            // A new copy each time on the dev server: a new return rather than "uploaded before".
            if live { pdf.append(Data("\n%gallery \(UUID().uuidString)\n".utf8)) }
            return .data(pdf, fileName: "Zalando retourlabel.pdf")
        }
    }

    static func file(_ name: String, _ ext: String) -> Data {
        Bundle.main.url(forResource: name, withExtension: ext).flatMap { try? Data(contentsOf: $0) } ?? Data()
    }
}

private struct LabelImportGalleryToken: SessionTokenProvider {
    let token: String
    func currentToken() async -> String? { token }
    func sessionRejected(token: String) async {}
}
#endif
