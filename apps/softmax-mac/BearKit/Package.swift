// swift-tools-version: 5.9
import PackageDescription
let package = Package(
    name: "BearKit", platforms: [.macOS(.v14), .iOS(.v17)],
    products: [.library(name: "BearKit", targets: ["BearKit"])],
    targets: [
        .target(name: "BearKit", path: ".", exclude: ["Tests", "README.md"],
                sources: ["Sources/BearKit"], resources: [.copy("Assets")]),
        .testTarget(name: "BearKitTests", dependencies: ["BearKit"])
    ]
)
