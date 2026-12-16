// swift-tools-version: 6.0
import PackageDescription
let package = Package(
    name: "CogletDeferral",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "tool-deferral", targets: ["CogletDeferral"])],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "CogletDeferral", dependencies: [.product(name: "CogletSurface", package: "surface-swift")]),
        .testTarget(name: "CogletDeferralTests", dependencies: ["CogletDeferral"])
    ]
)
