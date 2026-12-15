import Foundation
import InventoryCore
import Testing

// Parity vectors from the real RN clients (Fixtures/generator/client-vectors.test.ts). Build 18's
// household, recognition and backup clients went with build 19, and with them the vectors'
// client sections; what stays checked is the JS coercion they relied on, which InventoryCore keeps.

private struct ClientVectors: Decodable {
    /// A number, null for NaN, or "Infinity" / "-Infinity".
    enum Number: Decodable {
        case number(Double)
        case string(String)
        case null

        init(from decoder: any Decoder) throws {
            let container = try decoder.singleValueContainer()
            if container.decodeNil() { self = .null }
            else if let value = try? container.decode(Double.self) { self = .number(value) }
            else { self = .string(try container.decode(String.self)) }
        }
    }

    struct CoercionCase: Decodable {
        let json: String
        let string: String
        let number: Number
        let numberString: String?
    }

    let coercion: [CoercionCase]

    static func load() throws -> ClientVectors {
        let url = try #require(
            Bundle.module.url(forResource: "client-vectors", withExtension: "json", subdirectory: "Fixtures"),
            "missing fixture client-vectors.json"
        )
        return try JSONDecoder().decode(ClientVectors.self, from: Data(contentsOf: url))
    }
}

@Suite("RN client parity vectors")
struct ClientVectorTests {
    @Test("String(), Number() and Number#toString agree with JS")
    func coercion() throws {
        for vector in try ClientVectors.load().coercion {
            let value = try #require(JSONValue.parse(Data(vector.json.utf8)), "\(vector.json)")
            #expect(value.jsString == vector.string, "String(\(vector.json))")
            let number = value.jsNumber
            switch vector.number {
            case .null: #expect(number == nil, "Number(\(vector.json))")
            case .number(let expected): #expect(number == expected, "Number(\(vector.json))")
            case .string("Infinity"): #expect(number == .infinity, "Number(\(vector.json))")
            case .string("-Infinity"): #expect(number == -.infinity, "Number(\(vector.json))")
            default: Issue.record("unexpected vector \(vector.json)")
            }
            if let numberString = vector.numberString, case .number(let raw) = value {
                #expect(jsNumberString(raw) == numberString, "(\(vector.json)).toString()")
            }
        }
    }
}
