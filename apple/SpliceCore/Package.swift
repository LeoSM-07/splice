// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "SpliceCore",
    platforms: [.iOS(.v17), .tvOS(.v17)],
    products: [
        .library(name: "SpliceCore", targets: ["SpliceCore"]),
    ],
    targets: [
        .binaryTarget(name: "SpliceCoreFFI", path: "SpliceCoreFFI.xcframework"),
        .target(
            name: "SpliceCore",
            dependencies: ["SpliceCoreFFI"],
            path: "Sources/SpliceCore"
        ),
    ],
    swiftLanguageVersions: [.v5]
)
