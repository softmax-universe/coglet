// swift-tools-version: 6.0
import PackageDescription

// Exercise the actual app source against a test-only Objective-C Speech boundary.
// Keep these native framework tests out of portable Linux discovery.
var nativeMacTargets: [Target] = []
var browserProducts: [Product] = []
#if os(macOS)
browserProducts = [
    .library(name: "SoftmaxBrowser", targets: ["SoftmaxBrowser"]),
    .library(name: "SoftmaxBrowserKit", targets: ["SoftmaxBrowserKit"]),
    .library(name: "SoftmaxBrowserRuntime", targets: ["SoftmaxBrowserRuntime"])
]
nativeMacTargets = [
    .target(name: "SpeechCallbackFixture", path: "Tests/SpeechCallbackFixture", publicHeadersPath: "include"),
    .testTarget(name: "LocalSpeechInputTests", dependencies: ["SoftmaxCore", "SpeechCallbackFixture"]),
    .target(
        name: "SoftmaxScreen",
        dependencies: [
            .product(name: "CogletSurface", package: "surface-swift"),
            .product(name: "CogletTypes", package: "surface-swift")
        ],
        path: "Sources/SoftmaxApp/Screen"
    ),
    .testTarget(
        name: "ScreenCaptureExclusionTests",
        dependencies: [
            "SoftmaxScreen",
            .product(name: "CogletSurface", package: "surface-swift"),
            .product(name: "CogletTypes", package: "surface-swift")
        ]
    ),
    // S4a browser bridge. Kit = framing, trust, private socket, host relay (shared by the
    // bundled SoftmaxBrowserHost helper and the app); SoftmaxBrowser = app-side adapter.
    .target(name: "SoftmaxBrowserKit", path: "BrowserHost/Sources/SoftmaxBrowserKit"),
    .executableTarget(name: "SoftmaxBrowserHost", dependencies: ["SoftmaxBrowserKit"], path: "BrowserHost/Sources/SoftmaxBrowserHost"),
    .target(
        name: "SoftmaxBrowser",
        dependencies: [
            "SoftmaxBrowserKit",
            "SoftmaxScreen",
            .product(name: "CogletTypes", package: "surface-swift")
        ],
        path: "Sources/SoftmaxApp/Browser"
    ),
    .target(
        name: "SoftmaxBrowserRuntime",
        dependencies: ["SoftmaxCore", "SoftmaxBrowser", "SoftmaxBrowserKit", .product(name: "CogletTypes", package: "surface-swift")],
        path: "Sources/SoftmaxApp/BrowserRuntime"
    ),
    .testTarget(
        name: "BrowserBridgeProtocolTests",
        dependencies: ["SoftmaxBrowserRuntime", "SoftmaxCore", "SoftmaxBrowser", "SoftmaxBrowserKit", "SoftmaxScreen", .product(name: "CogletTypes", package: "surface-swift")],
        path: "Tests/BrowserBridgeProtocolTests"
    ),
    .target(name: "OverlayWorkerSupport", path: "OverlayWorkerSupport"),
    .target(name: "SoftmaxOverlay", dependencies: ["OverlayWorkerSupport"], path: "Sources/SoftmaxApp/Overlay"),
    .executableTarget(name: "SoftmaxOverlayWorker", dependencies: ["OverlayWorkerSupport"], path: "OverlayWorker",
        linkerSettings: [.linkedFramework("JavaScriptCore"), .linkedFramework("CoreText"), .linkedFramework("Security")]),
    .testTarget(name: "OverlayCoreTests", dependencies: ["SoftmaxOverlay", "SoftmaxOverlayWorker"], path: "Tests/OverlayCoreTests")
]
#endif

let package = Package(
    name: "SoftmaxCore",
    platforms: [.macOS(.v14)],
    products: [.library(name: "SoftmaxCore", targets: ["SoftmaxCore"])] + browserProducts,
    dependencies: [
        .package(path: "../../surfaces/face-mac"),
        .package(path: "../../sdk/surface-swift"),
        .package(path: "MCPHost")
    ],
    targets: [
        .target(name: "SoftmaxCore", dependencies: [.product(name: "FaceMac", package: "face-mac"), .product(name: "MCPHostCore", package: "MCPHost")]),
        .testTarget(name: "SoftmaxCoreTests", dependencies: ["SoftmaxCore", .product(name: "FaceMac", package: "face-mac"), .product(name: "MCPHostCore", package: "MCPHost")])
    ] + nativeMacTargets
)
