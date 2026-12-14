#if DEBUG
// DEBUG only (dev-loop.md, "Demo mode"): kept out of Release builds.
import Foundation
import HTTPTypes
import OpenAPIRuntime

/// Inventory's answers in demo mode (`-demo YES`): one sync page with a small household's
/// inventory over the demo person's spaces (`Demo/Fixtures/inventory-sync.json`), photo
/// suggestions off. Everything else is the transport's 404, so a write in demo mode says it was
/// refused rather than pretending.
struct InventoryDemoResponder: DemoResponder {
    func respond(to request: HTTPRequest, body: HTTPBody?, operationID: String) async throws -> (HTTPResponse, HTTPBody?)? {
        switch operationID {
        case "inventory_sync_pull":
            return DemoTransport.fixture("inventory-sync").map { DemoTransport.json($0) }
        case "inventory_import_create":
            // `-inventoryShow importOffer`: everything added, one container's short code taken.
            let data = if let body { try await Data(collecting: body, upTo: 50 * 1024 * 1024) } else { Data() }
            return DemoTransport.json(Self.importReport(for: data))
        case "recognize_status_get":
            return DemoTransport.json(Data(#"{"available":false,"max_image_bytes":5242880,"accepted_types":["image/jpeg","image/png","image/webp","image/gif"]}"#.utf8))
        default:
            return nil
        }
    }

    /// An `InventoryImportReport` for a bundle: every row created.
    private static func importReport(for bundle: Data) -> Data {
        let object = (try? JSONSerialization.jsonObject(with: bundle)) as? [String: Any] ?? [:]
        func tally(_ key: String) -> [String: Int] {
            ["created": (object[key] as? [Any])?.count ?? 0, "updated": 0, "unchanged": 0, "restored": 0, "skipped": 0]
        }
        let containers = object["containers"] as? [[String: Any]] ?? []
        let changed: [[String: String]] = containers.first { $0["kind"] as? String != "system" }.flatMap { container in
            guard let id = container["id"] as? String, let old = container["short_code"] as? String else { return nil }
            return [["container_id": id, "old": old, "new": "K7Q2"]]
        } ?? []
        let report: [String: Any] = [
            "space_id": object["space_id"] as? String ?? "",
            "counts": [
                "places": tally("places"), "containers": tally("containers"), "items": tally("items"),
                "tags": tally("tags"), "item_tags": tally("item_tags"), "qr_bindings": tally("qr_bindings"),
                "photos": tally("photos"),
            ],
            "skipped": [],
            "short_codes_changed": changed,
            "photos_awaiting_content": [],
        ]
        return (try? JSONSerialization.data(withJSONObject: report)) ?? Data()
    }
}
#endif
