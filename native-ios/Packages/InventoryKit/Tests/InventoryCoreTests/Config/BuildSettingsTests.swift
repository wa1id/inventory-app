import Foundation
import InventoryTestSupport
import Testing

// Build 18 read its recognition, backup and household endpoints from `INV…` Info.plist keys
// (the native `AppConfig`, retired with them in build 19). These tests keep them out of the
// committed Info.plist and xcconfigs, and check every configuration points at the Thuis server.

/// The Info.plist keys build 18's `AppConfig` read.
private let retiredInfoKeys = [
    "INVAppEnvironment", "INVRecognitionURL", "INVRecognitionKey", "INVRecognitionTimeoutMs",
    "INVSyncURL", "INVSyncKey", "INVSyncTimeoutMs", "INVHouseholdOrigin",
]

@Suite("Build settings (Config/*.xcconfig, App/Resources/Info.plist)", .enabled(if: BuildFiles.present))
struct BuildSettingsTests {
    @Test("build 18's INV keys are gone from Info.plist and the xcconfigs (inventory, migration.md)")
    func infoPlistKeys() throws {
        let plist = try BuildFiles.infoPlist()
        for key in retiredInfoKeys {
            #expect(plist[key] == nil, "\(key)")
        }
        #expect(plist.keys.filter { $0.hasPrefix("INV") }.isEmpty)
        #expect(plist["THUISOrigin"] as? String == "$(THUIS_ORIGIN)")
    }

    @Test("no configuration sets an endpoint or key for the retired services, and each points at the Thuis server", arguments: [
        "Debug", "Preview", "Release",
    ])
    func configurations(name: String) throws {
        let info = try BuildFiles.expandedInfo(configuration: name)
        // Nothing left for Vercel recognition, the Worker backup or the household server.
        for key in retiredInfoKeys {
            #expect(info[key] == nil, "\(key)")
        }
        #expect(info["THUISOrigin"] as? String == "https://thuis.wystudio.be")
        let settings = try BuildFiles.settings("\(name).xcconfig")
        #expect(settings.keys.filter { $0.hasPrefix("INV_") && $0 != "INFOPLIST_PREPROCESSOR_DEFINITIONS" }.isEmpty, "\(settings.keys.sorted())")
    }
}

private enum BuildFiles {
    /// native-ios/, six levels above this file.
    static let root: URL = {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<6 {
            url.deleteLastPathComponent()
        }
        return url
    }()

    static var present: Bool {
        FileManager.default.fileExists(atPath: root.appendingPathComponent("App/Resources/Info.plist").path)
            && FileManager.default.fileExists(atPath: root.appendingPathComponent("Config/Shared.xcconfig").path)
    }

    /// Info.plist goes through the C preprocessor (`INFOPLIST_PREPROCESS`, for the Debug-only
    /// local-network keys): its directive lines are dropped here, so every conditional key is read.
    static func infoPlist() throws -> [String: Any] {
        let text = try String(contentsOf: root.appendingPathComponent("App/Resources/Info.plist"), encoding: .utf8)
        let plain = text.components(separatedBy: "\n").filter { !$0.hasPrefix("#") }.joined(separator: "\n")
        return try #require(PropertyListSerialization.propertyList(from: Data(plain.utf8), format: nil) as? [String: Any])
    }

    /// The build settings an xcconfig defines, following its non-optional includes in order.
    static func settings(_ name: String) throws -> [String: String] {
        let text = try String(contentsOf: root.appendingPathComponent("Config/\(name)"), encoding: .utf8)
        var result: [String: String] = [:]
        for rawLine in text.components(separatedBy: .newlines) {
            var line = rawLine
            if let comment = line.range(of: "//") {
                line = String(line[..<comment.lowerBound])
            }
            line = line.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("#include?") { continue }
            if line.hasPrefix("#include") {
                let included = line.components(separatedBy: "\"").dropFirst().first ?? ""
                result.merge(try settings(included)) { _, new in new }
                continue
            }
            guard let equals = line.firstIndex(of: "=") else { continue }
            let key = line[..<equals].trimmingCharacters(in: .whitespaces)
            let value = line[line.index(after: equals)...].trimmingCharacters(in: .whitespaces)
            result[key] = value.replacingOccurrences(of: "$()", with: "")
        }
        return result
    }

    /// Info.plist with `$(VAR)` references expanded for one configuration.
    static func expandedInfo(configuration: String) throws -> [String: Any] {
        let values = try settings("\(configuration).xcconfig")
        var info: [String: Any] = [:]
        for (key, value) in try infoPlist() {
            guard let text = value as? String, text.hasPrefix("$("), text.hasSuffix(")") else {
                info[key] = value
                continue
            }
            let variable = String(text.dropFirst(2).dropLast())
            info[key] = values[variable] ?? ""
        }
        return info
    }
}
