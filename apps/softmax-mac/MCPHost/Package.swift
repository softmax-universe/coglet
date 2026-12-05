// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "SoftmaxMCPHost",
    platforms: [.macOS(.v14)],
    products: [.library(name: "MCPHostCore", targets: ["MCPHostCore"]),
               .executable(name: "SoftmaxMCPHost", targets: ["SoftmaxMCPHost"])],
    dependencies: [.package(path: "../../../sdk/surface-swift")],
    targets: [
        .target(name: "MCPHostPlatform"),
        .target(name: "MCPHostCore", dependencies: [
            "MCPHostPlatform",
            .product(name: "CogletSurface", package: "surface-swift"),
            .product(name: "CogletTypes", package: "surface-swift")]),
        .executableTarget(name: "SoftmaxMCPHost", dependencies: ["MCPHostCore", "MCPHostPlatform"]),
        .testTarget(name: "MCPAdapterTests", dependencies: ["MCPHostCore", "MCPHostPlatform"])
    ]
)
