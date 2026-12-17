// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "LastSeenReplay",
    platforms: [.macOS(.v14)],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "LastSeenReplay", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "LastSeenReplayTests", dependencies: ["LastSeenReplay"])
    ]
)
