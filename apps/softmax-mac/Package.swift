// swift-tools-version: 6.0
import PackageDescription

// Exercise the actual app source against a test-only Objective-C Speech boundary.
// Keep these native framework tests out of portable Linux discovery.
var nativeMacTargets: [Target] = []
#if os(macOS)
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
    products: [.library(name: "SoftmaxCore", targets: ["SoftmaxCore"])],
    dependencies: [
        .package(path: "../../surfaces/face-mac"),
        .package(path: "../../sdk/surface-swift")
    ],
    targets: [
        .target(name: "SoftmaxCore", dependencies: [.product(name: "FaceMac", package: "face-mac")]),
        .testTarget(name: "SoftmaxCoreTests", dependencies: ["SoftmaxCore", .product(name: "FaceMac", package: "face-mac")])
    ] + nativeMacTargets
)
