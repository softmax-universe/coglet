// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "BabybearFace",
    platforms: [.macOS(.v14)],
    products: [.library(name: "BabybearFace", targets: ["BabybearFace"])],
    targets: [
        .target(name: "BabybearFace", exclude: ["BearClay.metal"], resources: [.process("Resources")]),
        .testTarget(name: "BabybearFaceTests", dependencies: ["BabybearFace"])
    ],
    swiftLanguageVersions: [.v5]
)
