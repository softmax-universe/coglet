// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "UnbiddenRecallReplay",
    platforms: [.macOS(.v14)],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "UnbiddenRecallReplay", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "UnbiddenRecallReplayTests", dependencies: ["UnbiddenRecallReplay"])
    ]
)
