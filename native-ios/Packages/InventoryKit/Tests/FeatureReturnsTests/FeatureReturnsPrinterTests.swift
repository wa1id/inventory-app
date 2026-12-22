import AppCore
import Foundation
@testable import FeatureReturns
import LabelEditor
import Testing
import ThuisAPI

@MainActor
@Suite("Returns printer: one key per tap, the recently-printed question, the printer's state")
struct FeatureReturnsPrinterTests {
    let caseID = FeatureReturnsFixtures.labelCase

    func printer(_ transport: FeatureReturnsReplayTransport, keys: FeatureReturnsKeys = FeatureReturnsKeys()) -> ReturnsPrinter {
        ReturnsPrinter(client: FeatureReturnsFixtures.client(transport), texts: FeatureReturnsFixtures.texts(), makeKey: { keys.next() }, sleep: { _ in })
    }

    func status(_ state: String) throws -> FeatureReturnsAnswer {
        .json(try FeatureReturnsFixtures.edited("printing_status_get.ready") { object in
            object["state"] = state
            object["ready"] = state == "ready"
        })
    }

    @Test("each tap sends {copies: 1, confirm: false} with its own key")
    func keyPerTap() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_print", with: try .fixture("returns_case_print.accepted", status: .accepted))
        let printer = printer(transport)
        var sentTo: [String] = []
        printer.onSent = { sentTo.append($0) }

        #expect(await printer.print(caseID: caseID) == .sent(message: "Sent to the printer."))
        #expect(await printer.print(caseID: caseID) == .sent(message: "Sent to the printer."))
        let sent = transport.sent("returns_case_print")
        #expect(sent.map { $0.header("Idempotency-Key") } == ["key-1", "key-2"])
        #expect(sent[0].json["copies"] as? Int == 1)
        #expect(sent[0].json["confirm"] as? Bool == false)
        #expect(sentTo == [caseID, caseID])
    }

    @Test("a transport failure of the same tap is retried once with the same key")
    func transportRetrySameKey() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_print", with: .offline, try .fixture("returns_case_print.replayed", status: .accepted))
        let printer = printer(transport)
        #expect(await printer.print(caseID: caseID) == .sent(message: "Sent to the printer."))
        #expect(transport.sent("returns_case_print").map { $0.header("Idempotency-Key") } == ["key-1", "key-1"])

        let offline = FeatureReturnsReplayTransport()
        offline.answer("returns_case_print", with: .offline)
        #expect(await self.printer(offline).print(caseID: caseID) == .failed(message: "Needs internet. Try again when you’re online."))
        #expect(offline.sent("returns_case_print").count == 2)
    }

    @Test("503 print_in_progress waits a second and asks again with the same key")
    func printInProgressSameKey() async throws {
        let busy = FeatureReturnsAnswer.json(Data(#"{"type":"/problems/service-unavailable","title":"Busy","status":503,"detail":"Another request with this key is recording its print. Try again.","code":"service_unavailable","reason":"returns.print_in_progress","params":{}}"#.utf8), status: .serviceUnavailable)
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_print", with: busy, busy, try .fixture("returns_case_print.replayed", status: .accepted))
        let slept = FeatureReturnsSleeps()
        let keys = FeatureReturnsKeys()
        let printer = ReturnsPrinter(client: FeatureReturnsFixtures.client(transport), texts: FeatureReturnsFixtures.texts(), makeKey: { keys.next() }, sleep: { slept.record($0) })
        #expect(await printer.print(caseID: caseID) == .sent(message: "Sent to the printer."))
        #expect(transport.sent("returns_case_print").map { $0.header("Idempotency-Key") } == ["key-1", "key-1", "key-1"])
        #expect(slept.durations == [.seconds(1), .seconds(1)])
    }

    @Test("recently printed asks, and yes sends confirm: true with a new key")
    func confirmWithNewKey() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_print", with: try .fixture("returns_case_print.recently_printed", status: .conflict), try .fixture("returns_case_print.confirmed", status: .accepted))
        let printer = printer(transport)
        let first = await printer.print(caseID: caseID)
        #expect(first == .askAgain(question: "Print again?", detail: "This label was printed less than a minute ago. Print it again?"))
        #expect(await printer.printAgain(caseID: caseID) == .sent(message: "Sent to the printer."))
        let sent = transport.sent("returns_case_print")
        #expect(sent.map { $0.header("Idempotency-Key") } == ["key-1", "key-2"])
        #expect(sent[1].json["confirm"] as? Bool == true)
    }

    @Test("the question follows the last print's status and minutes")
    func questionWords() {
        let sent = ThuisProblem(status: 409, code: .conflict, reason: "returns.recently_printed", params: ["minutes": "3", "status": "sent"], type: "/problems/recently-printed")
        #expect(ReturnsPrinter.question(for: sent) == ("Send it again?", "This label was sent to the printer 3 minutes ago and hasn’t come out yet. Send it again?"))
        let printed = ThuisProblem(status: 409, code: .conflict, reason: "returns.recently_printed", params: ["minutes": "1", "status": "printed"], type: "/problems/recently-printed")
        #expect(ReturnsPrinter.question(for: printed).detail == "This label was printed 1 minute ago. Print it again?")
    }

    @Test("the printer's state is worded before Print and after sending; ready says nothing")
    func printerState() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("printing_status_get", with: try .fixture("printing_status_get.ready"), try status("computer_off"), try status("printer_off"), try status("not_set_up"))
        let printer = printer(transport)
        #expect(await printer.statusLine() == nil)
        #expect(await printer.statusLine() == "The printer’s computer is off. If it isn’t back within 2 minutes, the label won’t print.")
        #expect(await printer.statusLine() == "The printer is off. The label won’t print unless it’s on.")
        #expect(await printer.statusLine() == "No label printer is set up yet.")

        let off = FeatureReturnsReplayTransport()
        off.answer("returns_case_print", with: .json(try FeatureReturnsFixtures.edited("returns_case_print.accepted") { object in
            var printerStatus = object["printer"] as? [String: Any] ?? [:]
            printerStatus["state"] = "computer_off"
            printerStatus["ready"] = false
            object["printer"] = printerStatus
        }, status: .accepted))
        #expect(await self.printer(off).print(caseID: caseID) == .sent(message: "Sent to the printer. The printer’s computer is off. If it isn’t back within 2 minutes, the label won’t print."))
    }

    @Test("while the printer or its computer is off, Print asks first and sends nothing", arguments: [
        ("computer_off", "The printer’s computer is off. If it isn’t back within 2 minutes, the label won’t print."),
        ("printer_off", "The printer is off. The label won’t print unless it’s on."),
    ])
    func offAsksFirst(state: String, words: String) async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("printing_status_get", with: try status(state))
        transport.answer("returns_case_print", with: try .fixture("returns_case_print.accepted", status: .accepted))
        let printer = printer(transport)
        var sentTo: [String] = []
        printer.onSent = { sentTo.append($0) }

        #expect(await printer.print(caseID: caseID) == .printerOff(question: "Print anyway?", detail: words))
        #expect(transport.sent("returns_case_print").isEmpty)
        #expect(sentTo.isEmpty)

        // Yes: sent without asking about the printer again, and not as a "print again".
        #expect(await printer.printAnyway(caseID: caseID) == .sent(message: "Sent to the printer."))
        #expect(transport.sent("printing_status_get").count == 1)
        let sent = transport.sent("returns_case_print")
        #expect(sent.map { $0.header("Idempotency-Key") } == ["key-1"])
        #expect(sent[0].json["confirm"] as? Bool == false)
        #expect(sentTo == [caseID])
    }

    @Test("the state is read at the tap: a printer that came back prints without a question")
    func backOnAtTheTap() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("printing_status_get", with: try status("computer_off"), try .fixture("printing_status_get.ready"))
        transport.answer("returns_case_print", with: try .fixture("returns_case_print.accepted", status: .accepted))
        let printer = printer(transport)
        #expect(await printer.statusLine() == "The printer’s computer is off. If it isn’t back within 2 minutes, the label won’t print.")
        #expect(await printer.print(caseID: caseID) == .sent(message: "Sent to the printer."))
    }

    @Test("print anyway can still be asked about a recent print")
    func anywayThenRecentlyPrinted() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("printing_status_get", with: try status("computer_off"))
        transport.answer("returns_case_print", with: try .fixture("returns_case_print.recently_printed", status: .conflict), try .fixture("returns_case_print.confirmed", status: .accepted))
        let printer = printer(transport)
        #expect(await printer.printAnyway(caseID: caseID) == .askAgain(question: "Print again?", detail: "This label was printed less than a minute ago. Print it again?"))
        #expect(await printer.printAgain(caseID: caseID) == .sent(message: "Sent to the printer."))
    }

    @Test("refusals are worded: no printer, key reused")
    func refusals() async throws {
        let noPrinter = FeatureReturnsAnswer.json(Data(#"{"type":"/problems/conflict","title":"Conflict","status":409,"detail":"No printer has been set up yet.","code":"conflict","reason":"printing.no_printer","params":{}}"#.utf8), status: .conflict)
        let transport = FeatureReturnsReplayTransport()
        transport.answer("printing_status_get", with: try status("not_set_up"))
        transport.answer("returns_case_print", with: noPrinter, try .fixture("returns_case_print.print_key_reused", status: .unprocessableContent))
        let printer = printer(transport)
        #expect(await printer.print(caseID: caseID) == .failed(message: "No label printer is set up yet."))
        #expect(await printer.print(caseID: caseID) == .failed(message: "The print request got mixed up with another. Try again."))
    }
}
