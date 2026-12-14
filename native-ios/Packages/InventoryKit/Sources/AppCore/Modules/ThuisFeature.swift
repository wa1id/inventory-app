import Foundation

/// What core needs from each feature area (docs/thuis/README.md, "How the areas meet").
/// The app's composition root creates one per area and hands them to the shell.
@MainActor
public protocol ThuisFeature: EventSubscriber {
    /// The `/me` module key this feature serves.
    var key: ThuisModuleKey { get }
    /// Called after sign-in, at launch when signed in, and when the app returns to the foreground.
    func start() async
    /// Called on sign-out and when a different person signs in: drop in-memory state, stop work.
    /// The cache rows are erased by core through the area's ``CacheSchema``.
    func stop()
}
