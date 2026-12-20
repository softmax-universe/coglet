import Foundation
import XCTest
@testable import SoftmaxCore

final class MinecraftProcessArgumentsTests: XCTestCase {
    private func process(_ argv: [String], padding: Int = 1, environment: [String] = []) -> Data {
        var argc = Int32(argv.count)
        var data = withUnsafeBytes(of: &argc) { Data($0) }
        data.append(contentsOf: Array("/usr/bin/java".utf8) + [0])
        data.append(contentsOf: repeatElement(UInt8(0), count: padding))
        for value in argv + environment { data.append(contentsOf: value.utf8); data.append(0) }
        return data
    }
    func testAlignmentAndEntrypoints() {
        for padding in 1...8 {
            for entry in ["net.minecraft.client.main.Main", "KnotClient", "org.prismlauncher.EntryPoint",
                          "org.multimc.EntryPoint", "-Dminecraft.client.jar=/game.jar", "-Dfabric.gameJarPath=/game.jar"] {
                XCTAssertTrue(MinecraftProcessArguments.matches(process(["java", entry], padding: padding)))
            }
        }
        XCTAssertFalse(MinecraftProcessArguments.matches(process(["java", "KnotClient"], padding: 9)))
    }
    func testEnvironmentCannotIdentifyClientAndTruncatedArgvFails() {
        XCTAssertFalse(MinecraftProcessArguments.matches(process(["java"], environment: ["KnotClient"])))
        var truncated = process(["java", "KnotClient"])
        truncated.removeLast()
        XCTAssertFalse(MinecraftProcessArguments.matches(truncated))
        XCTAssertFalse(MinecraftProcessArguments.matches(Data(repeating: 0, count: 1_048_577)))
    }
    func testSelfExclusionAndLauncherExclusion() {
        for bundle in ["com.softmax.app", "com.softmax.app.proof"] {
            XCTAssertNil(MinecraftProcessArguments.normalizedBundleID(bundle, executable: "Softmax", minecraftArguments: false))
        }
        XCTAssertEqual(MinecraftProcessArguments.normalizedBundleID("com.mojang.minecraftlauncher", executable: "launcher", minecraftArguments: false), "com.mojang.minecraftlauncher")
        XCTAssertEqual(MinecraftProcessArguments.normalizedBundleID("com.mojang.minecraft.client", executable: "client", minecraftArguments: false), "com.mojang.minecraft")
        XCTAssertEqual(MinecraftProcessArguments.normalizedBundleID(nil, executable: "java", minecraftArguments: true), "java:minecraft-client")
        XCTAssertEqual(MinecraftProcessArguments.normalizedBundleID("pomme-client", executable: "client", minecraftArguments: false), "pomme-client")
    }
}
