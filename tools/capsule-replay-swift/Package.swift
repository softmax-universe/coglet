// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "CapsuleReplay",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "capsule-replay", targets: ["CapsuleReplay"])],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "CapsuleReplay", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "CapsuleReplayTests", dependencies: [
            "CapsuleReplay", .product(name: "CogletSurface", package: "surface-swift")
        ])
    ]
)
