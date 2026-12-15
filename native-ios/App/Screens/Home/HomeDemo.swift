#if DEBUG
import Foundation
import InventoryAppModels
import InventoryCore
import InventoryServices

/// DEBUG demo hooks for the home area: Home, Spaces and the Drop zone tab.
///
/// They let every state be screenshotted without tapping:
/// `mac.sh run out.png -demo YES -demoArea home -demoState <state> [-demoTab spaces|dropZone]`.
///
/// | State | What shows |
/// |---|---|
/// | `search` | "batteries" typed: Items with the totals line (AA batteries in two containers) |
/// | `searchPlaces` | "garage" typed: the summary, Spaces and containers, Kept in those places |
/// | `noResults` | "zebra" typed: "Nothing called “zebra”" with Add “zebra”… |
/// | `misspelt` | "drils" typed: corrected to "drill", with "No results for “drils”. Showing “drill” instead." |
/// | `backlog` | thirty more items waiting in the drop zone (the card, the badge, a long list) |
/// | `filed` | the drop zone emptied (Home without the card; "Everything is filed") |
/// | `empty` | no inventory: "Add an item" |
/// | `emptyLocal` | one space and nothing stored: "Add an item" |
/// | `refreshFailed` | the first reads answer, every later one fails as a server error (the stale-data banners) |
/// | `serverError` | every read fails as a server error (the error states) |
///
/// The failing states run on ``DemoRepositories`` over the seeded inventory.
enum HomeDemo {
    /// The container to run on for `state`, or nil for the default demo container (the seeded
    /// inventory in memory, or an empty one with `-demoSeed empty`). Called before anything
    /// shows; build it with `AppContainer.preview(platform: platform, …)` so nothing on the
    /// device is touched.
    @MainActor
    static func container(state: String, platform: AppPlatform) -> AppContainer? {
        switch state {
        case "empty", "emptyLocal":
            return AppContainer.preview(platform: platform, seed: false)
        case "refreshFailed":
            return AppContainer.preview(platform: platform, repositoryOverlay: DemoGate.overlay(DemoGate.answersFirst(for: .milliseconds(2500))))
        case "serverError":
            return AppContainer.preview(platform: platform, repositoryOverlay: DemoGate.overlay(DemoGate.failing))
        default:
            return nil
        }
    }

    /// Runs once the main shell shows, after `-demoTab` and before `-demoRoute`: put `app` in
    /// `state` (write records through `app.repositories`, start a model, show a notice).
    @MainActor
    static func run(state: String, app: AppContainer) async {
        do {
            switch state {
            case "search":
                try await addSecondBatteries(app)
                app.home.setQuery("batteries")
            case "searchPlaces":
                app.home.setQuery("garage")
            case "noResults":
                app.home.setQuery("zebra")
            case "misspelt":
                app.home.setQuery("drils")
            case "backlog":
                try await addBacklog(app)
            case "filed":
                for item in try await app.repositories.items.listUnsorted() {
                    _ = try await app.repositories.items.delete(item.id)
                }
                app.database.invalidate()
            case "emptyLocal":
                _ = try await app.repositories.spaces.create(CreateSpaceInput(name: "Garage", icon: "🧰", color: "#5B8DEF"))
                app.database.invalidate()
            case "refreshFailed":
                // Once the first reads have answered, every screen in front reads again and fails.
                try? await Task.sleep(for: .seconds(3))
                app.database.invalidate()
            default:
                break
            }
        } catch {
            ShellDemo.log.error("home demo \(state, privacy: .public) failed: \(String(describing: error), privacy: .public)")
        }
    }

    /// "AA batteries" in a second container, so the search shows the totals line.
    @MainActor
    private static func addSecondBatteries(_ app: AppContainer) async throws {
        let containers = try await app.repositories.containers.listAllWithSpace()
        guard let bin = containers.first(where: { $0.container.name == "Red bin" }) else { return }
        _ = try await app.repositories.items.create(ItemDraft(containerId: bin.id, name: "AA batteries", category: "Batteries", quantity: 4))
        app.database.invalidate()
    }

    /// Thirty more items waiting, named and unnamed, with a few counts.
    @MainActor
    private static func addBacklog(_ app: AppContainer) async throws {
        let names = ["Tent pegs", "Phone charger", "Spare bulbs", "Garden gloves", "Sticky notes", "USB stick", "Paint brush", "Bike lights", "Picture hooks", "Sellotape"]
        for index in 0..<30 {
            let name: String? = index % 4 == 3 ? nil : names[index % names.count]
            _ = try await app.repositories.items.create(ItemDraft(containerId: DropZone.containerId, name: name, quantity: index % 5 == 0 ? 3 : 1))
        }
        app.database.invalidate()
    }
}
#endif
