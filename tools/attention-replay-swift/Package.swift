// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "AttentionReplay",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "attention-replay", targets: ["AttentionReplay"])],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "AttentionReplay", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "AttentionReplayTests", dependencies: ["AttentionReplay"])
    ]
)
