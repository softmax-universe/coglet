// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "CogletPlanningTools",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "coglet-plan", targets: ["CogletPlan"])],
    dependencies: [.package(path: "../../sdk/surface-swift")],
    targets: [
        .executableTarget(name: "CogletPlan", dependencies: [
            .product(name: "CogletSurface", package: "surface-swift")
        ]),
        .testTarget(name: "CogletPlanTests", dependencies: ["CogletPlan", 
            .product(name: "CogletSurface", package: "surface-swift")
        ])
    ]
)
