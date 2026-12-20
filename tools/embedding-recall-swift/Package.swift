// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "EmbeddingRecallReplay",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "embedding-recall", targets: ["EmbeddingRecallReplay"])],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "EmbeddingRecallReplay", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")]),
        .testTarget(name: "EmbeddingRecallReplayTests", dependencies: ["EmbeddingRecallReplay"])
    ]
)
