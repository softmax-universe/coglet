// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "BeliefReplay",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "belief-replay", targets: ["BeliefReplay"])],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "BeliefReplay", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "BeliefReplayTests", dependencies: ["BeliefReplay"])
    ]
)
