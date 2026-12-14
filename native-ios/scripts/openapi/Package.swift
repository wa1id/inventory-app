// swift-tools-version: 6.2
import PackageDescription

// A tool package, never linked into the app: it only pins the generator that turns
// native-ios/openapi/thuis.json into Packages/InventoryKit/Sources/ThuisAPI/Generated.
// scripts/openapi/generate.sh runs it on the Mac (`swift run swift-openapi-generator ...`).
// The generator's version must match what the runtime in Packages/InventoryKit expects:
// bump both together (docs/thuis/api-client.md, "Regenerating").
let package = Package(
    name: "ThuisOpenAPITool",
    platforms: [.macOS(.v15)],
    dependencies: [
        .package(url: "https://github.com/apple/swift-openapi-generator.git", exact: "1.14.4"),
    ],
    targets: [
        // SwiftPM needs one target; the generator's executable product is what runs.
        .target(name: "ThuisOpenAPITool", path: "Sources"),
    ]
)
