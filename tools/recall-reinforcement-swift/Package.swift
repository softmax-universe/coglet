// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "RecallReplay",
    platforms: [.macOS(.v14)],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "RecallReplay", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "RecallReplayTests", dependencies: ["RecallReplay"])
    ]
)
