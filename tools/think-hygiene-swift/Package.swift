// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "ThinkHygieneReplay",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "think-hygiene-replay", targets: ["ThinkHygieneReplay"])],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "ThinkHygieneReplay", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "ThinkHygieneReplayTests", dependencies: ["ThinkHygieneReplay"])
    ]
)
