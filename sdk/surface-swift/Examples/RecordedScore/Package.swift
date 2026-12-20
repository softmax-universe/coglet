// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "RecordedScoreExample",
    platforms: [.macOS(.v14), .iOS(.v17)],
    dependencies: [.package(path: "../..")],
    targets: [.executableTarget(name: "RecordedScoreExample", dependencies: [
        .product(name: "CogletSurface", package: "surface-swift")
    ], path: "Sources")]
)
