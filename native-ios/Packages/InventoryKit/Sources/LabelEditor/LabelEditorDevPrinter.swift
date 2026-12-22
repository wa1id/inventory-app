#if DEBUG
// DEBUG only: the print step's printer until returns' `ReturnsPrinter` (FeatureReturns) exists,
// so the import flow can be run end to end against the dev server (a print lands as ZPL in
// ~/thuis-dev/prints/). Release builds never contain it: there the hosts pass returns' printer, or
// none (no Print button). Its few words are a developer's, in English and Dutch, not the app's
// copy (returns owns the print messages, returns.md "Print").
import AppCore
import Foundation
import ThuisAPI

/// `returns_case_print` as returns.md describes it: one `Idempotency-Key` per tap (reused for a
/// transport retry of the same tap), `confirm: true` with a new key after "Print again?".
@MainActor
public final class LabelEditorDevPrinter: LabelPrinting {
    let client: Client
    let texts: ProblemTexts
    let dutch: Bool

    public init(client: Client, texts: ProblemTexts, language: String = Locale.preferredLanguages.first ?? "en") {
        self.client = client
        self.texts = texts
        self.dutch = language.hasPrefix("nl")
    }

    public func statusLine() async -> String? {
        guard let status = try? await client.printingStatusGet().value({ try $0.ok.body.json }) else { return nil }
        switch status.state {
        case .ready: return nil
        case .computerOff: return dutch ? "De computer van de printer staat uit." : "The printer’s computer is off."
        case .printerOff: return dutch ? "De printer staat uit." : "The printer is off."
        case .notSetUp: return dutch ? "Er is nog geen printer ingesteld." : "No printer is set up yet."
        }
    }

    public func print(caseID: String) async -> LabelPrintOutcome {
        await send(caseID: caseID, confirm: false)
    }

    public func printAnyway(caseID: String) async -> LabelPrintOutcome {
        await send(caseID: caseID, confirm: false)
    }

    public func printAgain(caseID: String) async -> LabelPrintOutcome {
        await send(caseID: caseID, confirm: true)
    }

    private func send(caseID: String, confirm: Bool) async -> LabelPrintOutcome {
        let key = IdempotencyKey.make()
        for attempt in 0..<2 {
            do {
                let output = try await client.returnsCasePrint(
                    path: .init(caseId: caseID),
                    headers: .init(idempotencyKey: key.value),
                    body: .json(.init(confirm: confirm, copies: 1))
                )
                if case .accepted = output {
                    return .sent(message: dutch ? "Naar de printer gestuurd." : "Sent to the printer.")
                }
                let problem = output.problem
                if problem.type.hasSuffix("/recently-printed") {
                    return .askAgain(question: dutch ? "Opnieuw afdrukken?" : "Print again?", detail: problem.detail)
                }
                return .failed(message: texts.text(for: problem))
            } catch {
                if attempt == 1 { return .failed(message: LabelEditorProblems.offlineText) }
            }
        }
        return .failed(message: LabelEditorProblems.offlineText)
    }
}
#endif
