// swift-tools-version: 6.0
import PackageDescription
import Foundation

// SwiftPM evaluates manifests on the host, even when targeting Darwin.
let includeMacTargets = ProcessInfo.processInfo.environment["SWIFT_CROSS_DARWIN"] == "macos"
#if os(macOS)
let isMacOSHost = true
#else
let isMacOSHost = false
#endif

// Keep native targets out of portable Linux discovery unless cross-compiling.
var nativeMacTargets: [Target] = []
var browserProducts: [Product] = []
if isMacOSHost || includeMacTargets {
browserProducts = [
    .library(name: "BearKit", targets: ["BearKit"]),
    .library(name: "BabybearFace", targets: ["BabybearFace"]),
    .library(name: "SoftmaxRuntime", targets: ["SoftmaxRuntime"]),
    .library(name: "SoftmaxBrowser", targets: ["SoftmaxBrowser"]),
    .library(name: "SoftmaxBrowserKit", targets: ["SoftmaxBrowserKit"]),
    .library(name: "SoftmaxBrowserRuntime", targets: ["SoftmaxBrowserRuntime"])
]
nativeMacTargets = [
    .target(name: "BearKit", path: "BearKit", exclude: ["Tests", "README.md"],
        sources: ["Sources/BearKit"], resources: [.copy("Assets")], swiftSettings: [.swiftLanguageMode(.v5)]),
    .testTarget(name: "BearKitTests", dependencies: ["BearKit"], path: "BearKit/Tests/BearKitTests"),
    .target(name: "BabybearFace", path: "BabybearFace/Sources/BabybearFace",
        exclude: ["BearClay.metal"], resources: [.process("Resources")],
        swiftSettings: [.swiftLanguageMode(.v5)]),
    .testTarget(name: "BabybearFaceTests", dependencies: ["BabybearFace"],
        path: "BabybearFace/Tests/BabybearFaceTests"),
    // Runtime stays a separate module; WAMR lives only in the bundled cogletd.
    .target(name: "SoftmaxRuntime", dependencies: [
        "SoftmaxCore", "SoftmaxAppSurface", "MCPHostCore",
        .product(name: "CogletSurface", package: "surface-swift"),
        .product(name: "CogletTypes", package: "surface-swift")
    ], path: "Runtime/Sources/SoftmaxRuntime"),
    .testTarget(name: "RuntimeHostTests", dependencies: [
        "SoftmaxRuntime", "SoftmaxCore", "SoftmaxBrowserRuntime", "SoftmaxBrowser", "SoftmaxBrowserKit"
    ], path: "Runtime/Tests/RuntimeHostTests"),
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
}
#if os(macOS)
// Exercise the actual app source against a test-only Objective-C Speech boundary.
// Linux cross-compilation does not build this host-only Objective-C fixture.
nativeMacTargets += [
    .target(name: "SpeechCallbackFixture", path: "Tests/SpeechCallbackFixture", publicHeadersPath: "include"),
    .testTarget(name: "LocalSpeechInputTests", dependencies: [
        "SoftmaxCore", "SpeechCallbackFixture", .product(name: "FaceMac", package: "face-mac")
    ])
]
#endif

let package = Package(
    name: "SoftmaxCore",
    platforms: [.macOS(.v14)],
    products: [
        .library(name: "SoftmaxCore", targets: ["SoftmaxCore"]),
        .library(name: "SoftmaxAppSurface", targets: ["SoftmaxAppSurface"]),
        .library(name: "MCPHostCore", targets: ["MCPHostCore"]),
        .executable(name: "SoftmaxMCPHost", targets: ["SoftmaxMCPHost"])
    ] + browserProducts,
    dependencies: [
        .package(path: "../../surfaces/face-mac"),
        .package(path: "../../sdk/surface-swift")
    ],
    targets: [
        .target(name: "MCPHostPlatform", path: "MCPHost/Sources/MCPHostPlatform"),
        .target(name: "MCPHostCore", dependencies: [
            "MCPHostPlatform",
            .product(name: "CogletSurface", package: "surface-swift"),
            .product(name: "CogletTypes", package: "surface-swift")
        ], path: "MCPHost/Sources/MCPHostCore"),
        .executableTarget(name: "SoftmaxMCPHost", dependencies: ["MCPHostCore", "MCPHostPlatform"],
                          path: "MCPHost/Sources/SoftmaxMCPHost"),
        .testTarget(name: "MCPAdapterTests", dependencies: ["MCPHostCore", "MCPHostPlatform"],
                    path: "MCPHost/Tests/MCPAdapterTests"),
        .target(name: "SoftmaxAppSurface", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift"),
            .product(name: "CogletTypes", package: "surface-swift")
        ], path: "Surface/Sources/SoftmaxAppSurface"),
        .testTarget(name: "SoftmaxAppSurfaceTests", dependencies: [
            "SoftmaxAppSurface", .product(name: "CogletSurface", package: "surface-swift"),
            .product(name: "CogletTypes", package: "surface-swift")
        ], path: "Surface/Tests/SoftmaxAppSurfaceTests", exclude: ["Fixtures"]),
        .target(name: "SoftmaxCore", dependencies: [.product(name: "FaceMac", package: "face-mac"), "MCPHostCore"]),
        .testTarget(name: "SoftmaxCoreTests", dependencies: ["SoftmaxCore", .product(name: "FaceMac", package: "face-mac"), "MCPHostCore"])
    ] + nativeMacTargets
)