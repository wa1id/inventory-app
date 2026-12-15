import Foundation

// RN: src/services/ai/contract.ts. The suggestion types the Add sheet, the item screen and Quick
// Snap read. Build 19 gets suggestions from the Thuis server (FeatureInventory's
// `InventoryRecognitionClient`), which answers in these types; build 18's Vercel client is gone.

/// Why recognition produced no usable suggestion (RN `RecognitionFailureReason`).
public enum RecognitionFailureReason: String, Sendable, Hashable, CaseIterable {
    case notConfigured = "not_configured"
    case offline
    case timeout
    case rateLimited = "rate_limited"
    case serverError = "server_error"
    case malformedResponse = "malformed_response"
    case unsupportedVersion = "unsupported_version"
    case lowConfidence = "low_confidence"
    case unrecognized
}

/// An editable guess at what the photo shows (RN `RecognitionSuggestion`).
public struct RecognitionSuggestion: Sendable, Hashable {
    /// Never nil in a `.success` result; optional as in the RN type.
    public var name: String?
    public var category: String?
    public var tags: [String]
    /// 0…1.
    public var confidence: Double

    public init(name: String?, category: String?, tags: [String], confidence: Double) {
        self.name = name
        self.category = category
        self.tags = tags
        self.confidence = confidence
    }
}

/// What a recognition request came to (RN `RecognitionResult`). Never an error.
public enum RecognitionResult: Sendable, Hashable {
    case success(RecognitionSuggestion, contractVersion: Int)
    case failed(RecognitionFailureReason)
}
