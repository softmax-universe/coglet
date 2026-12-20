// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "BoxExport",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "box-export", targets: ["BoxExport"])],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "BoxExport", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "BoxExportTests", dependencies: ["BoxExport"])
    ]
)
