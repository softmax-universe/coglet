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

var faceDependencies: [Target.Dependency] = [
    .product(name: "CogletSurface", package: "surface-swift"),
    .product(name: "CogletTypes", package: "surface-swift")
]
if isMacOSHost || includeMacTargets {
    faceDependencies.append("FaceAudioKit")
}

let package = Package(
    name: "FaceMac",
    platforms: [.macOS(.v14)],
    products: [
        .library(name: "FaceMac", targets: ["FaceMac"]),
        .executable(name: "face-mac", targets: ["FaceMacHost"]),
        .executable(name: "face-acoustic", targets: ["FaceAcoustic"]),
        .library(name: "FaceAudioKit", targets: ["FaceAudioKit"])
    ],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .target(name: "FaceMac", dependencies: faceDependencies),
        .target(name: "FaceMacEmbeddingExample", dependencies: ["FaceMac", "FaceAudioKit", .product(name: "CogletSurface", package: "surface-swift")], path: "Examples"),
        .executableTarget(name: "FaceMacHost", dependencies: ["FaceMac", .product(name: "CogletSurface", package: "surface-swift"), .product(name: "CogletTypes", package: "surface-swift")]),
        .executableTarget(name: "FaceAcoustic", dependencies: ["FaceMac", "FaceAudioKit", .product(name: "CogletSurface", package: "surface-swift"), .product(name: "CogletTypes", package: "surface-swift")]),
        .testTarget(name: "FaceMacTests", dependencies: ["FaceMac"]),
        .target(name: "CAudioRing", publicHeadersPath: "include"),
        .target(name: "FaceAudioKit", dependencies: ["CAudioRing"]),
        .testTarget(name: "FaceAudioKitTests", dependencies: ["FaceAudioKit", "CAudioRing"])
    ]
)
if !isMacOSHost && !includeMacTargets {
// Portable semantic tests do not compile AVFoundation. Native CI still builds
// both audio targets and exercises the real production callbacks.
package.targets.removeAll { ["FaceAudioKit", "FaceAudioKitTests", "CAudioRing", "FaceMacEmbeddingExample", "FaceAcoustic"].contains($0.name) }
package.products.removeAll { ["FaceAudioKit", "face-acoustic"].contains($0.name) }
}
