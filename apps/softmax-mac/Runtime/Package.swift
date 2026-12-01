// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "SoftmaxRuntime", platforms: [.macOS(.v14)],
    products: [.library(name: "SoftmaxRuntime", targets: ["SoftmaxRuntime"])],
    dependencies: [.package(path: "../../../sdk/surface-swift"), .package(path: ".."), .package(path: "../Surface")],
    targets: [
        // S5a: WAMR is no longer linked into Softmax.app; it runs in the bundled
        // Contents/Helpers/cogletd child (scripts/build-runtime-helper.sh).
        .target(name: "SoftmaxRuntime", dependencies: [.product(name: "CogletSurface", package: "surface-swift"), .product(name: "SoftmaxAppSurface", package: "Surface")]),
        .testTarget(name: "RuntimeHostTests", dependencies: ["SoftmaxRuntime", .product(name: "SoftmaxCore", package: "softmax-mac")])
    ])
