// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "PairedChoiceEvalExample",
    platforms: [.macOS(.v14)],
    dependencies: [.package(path: "../..")],
    targets: [.executableTarget(name: "PairedChoiceEvalExample", dependencies: [
        .product(name: "CogletSurface", package: "surface-swift")
    ])]
)
