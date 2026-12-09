// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "SoftmaxRuntime", platforms: [.macOS(.v14)],
    products: [.library(name: "SoftmaxRuntime", targets: ["SoftmaxRuntime"])],
    dependencies: [.package(path: "../../../sdk/surface-swift"), .package(path: ".."), .package(path: "../Surface"), .package(path: "../MCPHost")],
    targets: [
        // S5a: WAMR is no longer linked into Softmax.app; it runs in the bundled
        // Contents/Helpers/cogletd child (scripts/build-runtime-helper.sh).
        // S4a: SoftmaxCore supplies only the runtime-neutral BrowserSurfaceMailbox (Foundation-only);
        // Runtime never depends on the App/SoftmaxBrowser targets.
        .target(name: "SoftmaxRuntime", dependencies: [.product(name: "CogletSurface", package: "surface-swift"), .product(name: "CogletTypes", package: "surface-swift"), .product(name: "SoftmaxAppSurface", package: "Surface"), .product(name: "SoftmaxCore", package: "softmax-mac"), .product(name: "MCPHostCore", package: "MCPHost")]),
        .testTarget(name: "RuntimeHostTests", dependencies: ["SoftmaxRuntime", .product(name: "SoftmaxCore", package: "softmax-mac"), .product(name: "SoftmaxBrowserRuntime", package: "softmax-mac"), .product(name: "SoftmaxBrowser", package: "softmax-mac"), .product(name: "SoftmaxBrowserKit", package: "softmax-mac")])
    ])
