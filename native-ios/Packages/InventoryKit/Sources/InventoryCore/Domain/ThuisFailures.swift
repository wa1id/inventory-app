import InventoryStrings

// Build 19 (Thuis): the inventory lives on the server, and the cache's repositories throw
// failures that already know their words (docs/thuis/api-client.md, "Problems"). They meet the
// screens through `describeError`, like the household's errors did.

/// Where an item that exists only on this phone stands (docs/thuis/cache-and-sync.md, "Drafts").
public enum ItemDraftStatus: Sendable, Hashable {
    /// Saved here, sent when online: "Waiting for internet".
    case waiting
    /// Being sent now.
    case sending
    /// The person must look: "This item may have been added already."
    case check
    /// The server refused it; the text says why. It stays until edited or deleted.
    case refused(String)
}

/// A failure that carries its own words for the screen: a server refusal or "needs internet".
/// ``describeError(_:context:subject:)`` asks it first.
public protocol DescribedFailure: Error {
    func describe(context: ErrorContext, subject: ErrorSubject) -> ErrorCopy
}
