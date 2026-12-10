// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "DailyLoopProof", platforms: [.macOS(.v14)], dependencies: [
    .package(path: "../../Runtime"), .package(path: "../../../../sdk/surface-swift")
], targets: [
    .executableTarget(name: "DailyLoopProof", dependencies: [
        .product(name: "SoftmaxRuntime", package: "Runtime"),
        .product(name: "CogletSurface", package: "surface-swift"),
        .product(name: "CogletTypes", package: "surface-swift")]),
    .testTarget(name: "DailyLoopProofTests", dependencies: ["DailyLoopProof", .product(name: "CogletTypes", package: "surface-swift")])
])
