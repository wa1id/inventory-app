#if DEBUG
// DEBUG only (dev-loop.md, "Demo mode"): the label import's answers in demo mode, from the
// recorded files beside it (Demo/Fixtures, kept out of Release by project.yml). Returns chains it
// in its `ReturnsFeatureEntry.demoResponder`; the label import gallery uses it directly.
import AppCore
import Foundation
import HTTPTypes
import OpenAPIRuntime

/// Answers the label editor's operations: an import (a PDF or a picture), the label, its pages,
/// Fit's suggestion, the frame (echoed back as saved), the saved position, the 1-bit preview,
/// and a print with the printer's state.
struct LabelImportDemoResponder: DemoResponder {
    func respond(to request: HTTPRequest, body: HTTPBody?, operationID: String) async throws -> (HTTPResponse, HTTPBody?)? {
        let path = request.path ?? ""
        switch operationID {
        case "returns_case_import":
            let bytes = try await Self.bytes(body)
            let name = bytes.starts(with: Data("%PDF-".utf8)) ? (Self.isTwoPages(bytes) ? "labelimport-label-two-pages" : "labelimport-import-pdf") : "labelimport-import-picture"
            if name == "labelimport-label-two-pages" {
                // The two-page label, uploaded before: the PDF import's return with this label.
                return Self.json(Self.detail(case: "labelimport-import-pdf", label: Self.object("labelimport-label-two-pages")))
            }
            return DemoTransport.fixture(name).map { DemoTransport.json($0, status: .created) }
        case "returns_label_create":
            return DemoTransport.fixture("labelimport-label-two-pages").map { DemoTransport.json($0, status: .created) }
        case "returns_label_get":
            return Self.label(in: path).map { Self.json($0) }
        case "returns_case_get":
            return DemoTransport.fixture("labelimport-case").map { DemoTransport.json($0) }
        case "returns_label_page_preview":
            let page = path.contains("/pages/1/") ? 1 : 0
            let picture: String
            switch Self.labelName(in: path) {
            case "labelimport-import-picture": picture = "labelimport-page-picture"
            case "labelimport-label-two-pages": picture = "labelimport-page-two-\(page)"
            default: picture = "labelimport-page-a4"
            }
            return Self.png(picture)
        case "returns_label_page_suggestion":
            return DemoTransport.fixture("labelimport-suggestion").map { DemoTransport.json($0) }
        case "returns_label_crop_set":
            guard var label = Self.label(in: path), let crop = try? JSONSerialization.jsonObject(with: try await Self.bytes(body)) as? [String: Any],
                  let rect = crop["rect"] as? [String: Double], let width = rect["width"], let height = rect["height"] else {
                return DemoTransport.problem(status: .unprocessableContent, code: "invalid", reason: "returns.frame_invalid")
            }
            label["crop"] = [
                "page_index": crop["page_index"] ?? 0,
                "rect": rect,
                "rotation": crop["rotation"] ?? 0,
                "scale_percent": 288 / max(min(width, height), 1) * 100,
                "source": "person",
            ] as [String: Any]
            label["version"] = ((label["version"] as? Int) ?? 1) + 1
            label["warnings"] = [] as [Any]
            return Self.json(label)
        case "returns_template_create":
            return DemoTransport.fixture("labelimport-template").map { DemoTransport.json($0, status: .created) }
        case "returns_label_preview":
            return Self.png("labelimport-label-preview")
        case "returns_case_print":
            let confirmed = (try? JSONSerialization.jsonObject(with: try await Self.bytes(body)) as? [String: Any])?["confirm"] as? Bool ?? false
            if !confirmed, UserDefaults.standard.bool(forKey: "demoPrintedRecently"), let recently = DemoTransport.fixture("labelimport-print-recently") {
                var (response, body) = DemoTransport.json(recently, status: .conflict)
                response.headerFields[.contentType] = "application/problem+json"
                return (response, body)
            }
            guard var accepted = Self.object("labelimport-print-accepted") else { return nil }
            accepted["printer"] = (accepted["printer"] as? [String: Any]).map(Self.printerState)
            return Self.json(accepted, status: .accepted)
        case "printing_status_get":
            return Self.object("labelimport-printing-status").map { Self.json(Self.printerState($0)) }
        default:
            return nil
        }
    }

    // MARK: Helpers

    /// The recorded printer (ready), or the state `-demoPrinter computer_off|printer_off|not_set_up`
    /// names.
    static func printerState(_ recorded: [String: Any]) -> [String: Any] {
        guard let state = UserDefaults.standard.string(forKey: "demoPrinter") else { return recorded }
        return recorded.merging(["state": state, "ready": state == "ready"]) { $1 }
    }

    static func bytes(_ body: HTTPBody?) async throws -> Data {
        guard let body else { return Data() }
        return try await Data(collecting: body, upTo: 32 * 1024 * 1024)
    }

    /// The two-page fixture says so in its page tree.
    static func isTwoPages(_ pdf: Data) -> Bool {
        pdf.range(of: Data("/Count 2".utf8)) != nil
    }

    static func object(_ fixture: String) -> [String: Any]? {
        DemoTransport.fixture(fixture).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
    }

    /// A fixture's label: the import's `label`, or the label itself.
    static func labelObject(_ fixture: String) -> [String: Any]? {
        guard let object = object(fixture) else { return nil }
        return object["label"] as? [String: Any] ?? object
    }

    /// Which fixture's label the request is about (by the id in its path).
    static func labelName(in path: String) -> String {
        for name in ["labelimport-import-picture", "labelimport-label-two-pages", "labelimport-import-pdf"] {
            if let id = labelObject(name)?["id"] as? String, path.contains(id) { return name }
        }
        return "labelimport-import-pdf"
    }

    static func label(in path: String) -> [String: Any]? {
        labelObject(labelName(in: path))
    }

    /// An import answer of `fixture`'s return with `label`, as a file uploaded before.
    static func detail(case fixture: String, label: [String: Any]?) -> [String: Any] {
        var detail = object(fixture) ?? [:]
        detail["label"] = label
        detail["already_imported"] = true
        return detail
    }

    static func json(_ object: [String: Any], status: HTTPResponse.Status = .ok) -> (HTTPResponse, HTTPBody?) {
        DemoTransport.json((try? JSONSerialization.data(withJSONObject: object)) ?? Data(), status: status)
    }

    static func png(_ name: String) -> (HTTPResponse, HTTPBody?)? {
        guard let url = Bundle.main.url(forResource: name, withExtension: "png"), let data = try? Data(contentsOf: url) else { return nil }
        var response = HTTPResponse(status: .ok)
        response.headerFields[.contentType] = "image/png"
        return (response, HTTPBody(data))
    }
}
#endif
