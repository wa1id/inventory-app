import AppCore
import Foundation
import InventoryStrings
import LabelEditor
import OpenAPIRuntime
import ThuisAPI

/// Prints a return's label (returns.md, "Print"), for the case screen and, through
/// ``LabelPrinting``, label editor's import flow in the app and the share extension.
///
/// - One `Idempotency-Key` per tap; the same key again only for a transport failure of that tap
///   and for a 503 `returns.print_in_progress` (after a second).
/// - 409 `/problems/recently-printed`: the question, with the console's sentence; yes sends
///   `confirm: true` with a **new** key.
/// - The printer's state is read before Print and worded; Print stays enabled whatever it is.
@MainActor
public final class ReturnsPrinter: LabelPrinting {
    let client: Client
    let texts: ProblemTexts
    let makeKey: @Sendable () -> IdempotencyKey
    let sleep: @Sendable (Duration) async throws -> Void
    /// Called with the case id after the server took a print (the case screen refreshes).
    public var onSent: (@MainActor (String) -> Void)?

    /// Transport failures of one tap retried with the same key.
    static let transportRetries = 1
    /// `print_in_progress` answers of one tap waited out with the same key.
    static let busyRetries = 3

    public init(
        client: Client,
        texts: ProblemTexts,
        makeKey: @escaping @Sendable () -> IdempotencyKey = { IdempotencyKey.make() },
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.client = client
        self.texts = texts
        self.makeKey = makeKey
        self.sleep = sleep
    }

    // MARK: LabelPrinting

    public func statusLine() async -> String? {
        guard let status = try? await client.printingStatusGet().value({ try $0.ok.body.json }) else { return nil }
        return Self.words(for: status.state)
    }

    public func print(caseID: String) async -> LabelPrintOutcome {
        await send(caseID: caseID, confirm: false)
    }

    public func printAgain(caseID: String) async -> LabelPrintOutcome {
        await send(caseID: caseID, confirm: true)
    }

    // MARK: Words

    /// The printer's state in a sentence; nil when it is ready.
    nonisolated public static func words(for state: Components.Schemas.PrinterState) -> String? {
        typealias T = L10n.Returns.Print
        switch state {
        case .ready: return nil
        case .computerOff: return T.computerOff
        case .printerOff: return T.printerOff
        case .notSetUp: return T.notSetUp
        }
    }

    /// The question for a `recently_printed` refusal: "Print again?" when it came out, else
    /// "Send it again?", and the console's sentence with the minutes.
    nonisolated public static func question(for problem: ThuisProblem) -> (question: String, detail: String) {
        typealias T = L10n.Returns.Print
        let minutes = Int(problem.params["minutes"] ?? "") ?? 0
        if problem.params["status"] == "printed" {
            return (T.againPrintedTitle, minutes <= 0 ? T.printedJustNow : T.printedMinutesAgo(count: minutes))
        }
        return (T.againSentTitle, minutes <= 0 ? T.sentJustNow : T.sentMinutesAgo(count: minutes))
    }

    // MARK: Sending

    private func send(caseID: String, confirm: Bool) async -> LabelPrintOutcome {
        let key = makeKey()
        var transport = Self.transportRetries
        var busy = Self.busyRetries
        while true {
            let output: Operations.ReturnsCasePrint.Output
            do {
                output = try await client.returnsCasePrint(
                    path: .init(caseId: caseID),
                    headers: .init(idempotencyKey: key.value),
                    body: .json(.init(confirm: confirm, copies: 1))
                )
            } catch {
                if case .offline = ReturnsAPI.failure(for: error), transport > 0 {
                    transport -= 1
                    continue
                }
                return .failed(message: ReturnsAPI.failure(for: error).text(texts))
            }
            if case .accepted(let accepted) = output, let result = try? accepted.body.json {
                onSent?(caseID)
                var message = L10n.Returns.Print.sent
                if let why = Self.words(for: result.printer.state) { message += " " + why }
                return .sent(message: message)
            }
            let problem = output.problem
            if problem.reason == "returns.print_in_progress", busy > 0 {
                busy -= 1
                try? await sleep(.seconds(1))
                continue
            }
            if problem.status == 409, problem.type.hasSuffix("/recently-printed") {
                let words = Self.question(for: problem)
                return .askAgain(question: words.question, detail: words.detail)
            }
            return .failed(message: texts.text(for: problem))
        }
    }
}
