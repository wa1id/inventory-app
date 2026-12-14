import AppCore
import Foundation
import InventoryNetwork
import OpenAPIRuntime
import ThuisAPI

/// Photo suggestions from the Thuis server (`POST /api/v1/recognize`, inventory.md, "Photo
/// suggestions"), in the shape the Add sheet and Quick Snap already take (InventoryNetwork's
/// `RecognitionResult`). It asks `recognize_status_get` first and keeps the answer: when the
/// server has no recognition set up, nothing is sent and the screens hide suggestions. Limits
/// come back as their reason; nothing retries on a timer.
public actor InventoryRecognitionClient {
    /// The server's limit for the photo.
    public static let maxImageBytes = 5 * 1024 * 1024
    /// The server's limit for `name_hint`.
    public static let maxHintLength = 80

    private let client: Client
    private let language: String
    private var status: Components.Schemas.RecognizeStatus?
    /// The last refusal's reason (`recognize.too_many`, ...), for the screens' words.
    public private(set) var lastReason: String?

    public init(client: Client, language: String) {
        self.client = client
        self.language = language == "nl" ? "nl" : "en"
    }

    /// Whether the server offers suggestions (asked once, then remembered; nil after a failure).
    public func isAvailable() async -> Bool {
        if let status { return status.available }
        guard let output = try? await client.recognizeStatusGet(),
              let answer = try? output.value({ try $0.ok.body.json })
        else { return false }
        status = answer
        return answer.available
    }

    /// Forgets the status (a new session, the app came back).
    public func refreshStatus() {
        status = nil
    }

    /// A suggestion for the photo at `url`.
    public func recognize(imageAt url: URL, nameHint: String? = nil) async -> RecognitionResult {
        guard await isAvailable() else { return .failed(.notConfigured) }
        guard let data = try? Data(contentsOf: url), !data.isEmpty else { return .failed(.serverError) }
        guard data.count <= Self.maxImageBytes else { return .failed(.serverError) }
        let hint = nameHint.map { String($0.trimmingCharacters(in: .whitespacesAndNewlines).prefix(Self.maxHintLength)) }
        let body: Operations.RecognizeSuggestionCreate.Input.Body = switch Self.kind(of: data, url: url) {
        case .png: .png(HTTPBody(data))
        case .gif: .imageGif(HTTPBody(data))
        case .webp: .imageWebp(HTTPBody(data))
        case .jpeg: .jpeg(HTTPBody(data))
        }
        do {
            let output = try await client.recognizeSuggestionCreate(
                query: .init(nameHint: hint?.isEmpty == false ? hint : nil, language: language),
                body: body
            )
            let result = try output.value { try $0.ok.body.json }
            lastReason = nil
            switch result.outcome {
            case .suggested:
                guard let suggestion = result.suggestion else { return .failed(.unrecognized) }
                return .success(
                    RecognitionSuggestion(
                        name: suggestion.name,
                        category: suggestion.category,
                        tags: suggestion.tags,
                        confidence: suggestion.confidence
                    ),
                    contractVersion: 1
                )
            case .unrecognized:
                return .failed(.unrecognized)
            }
        } catch let problem as ThuisProblem {
            lastReason = problem.reason
            return .failed(Self.failure(for: problem))
        } catch {
            return .failed(InventoryServer.isTransport(error) ? .offline : .serverError)
        }
    }

    /// Build 18's failure words for each server reason.
    static func failure(for problem: ThuisProblem) -> RecognitionFailureReason {
        switch problem.reason {
        case "recognize.not_configured": .notConfigured
        case "recognize.busy", "recognize.too_many": .rateLimited
        case "recognize.timeout": .timeout
        default: problem.code == .tooManyRequests ? .rateLimited : .serverError
        }
    }

    enum ImageKind { case jpeg, png, gif, webp }

    /// The photo's real type, from its first bytes (the capture pipeline makes WebP).
    static func kind(of data: Data, url: URL) -> ImageKind {
        let bytes = [UInt8](data.prefix(12))
        if bytes.count >= 4, bytes[0] == 0x89, bytes[1] == 0x50, bytes[2] == 0x4E, bytes[3] == 0x47 { return .png }
        if bytes.count >= 3, bytes[0] == 0x47, bytes[1] == 0x49, bytes[2] == 0x46 { return .gif }
        if bytes.count >= 12, bytes[0] == 0x52, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x46,
           bytes[8] == 0x57, bytes[9] == 0x45, bytes[10] == 0x42, bytes[11] == 0x50 { return .webp }
        if bytes.count >= 2, bytes[0] == 0xFF, bytes[1] == 0xD8 { return .jpeg }
        switch url.pathExtension.lowercased() {
        case "png": return .png
        case "gif": return .gif
        case "webp": return .webp
        default: return .jpeg
        }
    }
}
