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
        case "recognize_status_get":
            return DemoTransport.json(Data(#"{"available":false,"max_image_bytes":5242880,"accepted_types":["image/jpeg","image/png","image/webp","image/gif"]}"#.utf8))
        default:
            return nil
        }
    }
}
#endif
