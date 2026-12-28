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
    func testMindustryLauncherArgumentsAndBounds() {
        let properties = ["-Dmindister.host=localhost", "-Dmindister.port=7000"]
        for padding in 1...8 {
            XCTAssertTrue(MindustryProcessArguments.matches(process(["java"] + properties + ["src/mindister/game/desktop/MindisterJoin.java"], padding: padding)))
            XCTAssertTrue(MindustryProcessArguments.matches(process(["java", "mindister.game.desktop.MindisterJoin"], padding: padding)))
        }
        for argv in [["java"], ["java", "Mindustry"], ["java", "KnotClient"],
                     ["java", "-Dmindister.host=localhost"], ["java", "-Dmindister.port=7000"],
                     ["java", "-Dmindister.host=", "-Dmindister.port=7000"]] {
            XCTAssertFalse(MindustryProcessArguments.matches(process(argv)))
        }
        XCTAssertFalse(MindustryProcessArguments.matches(process(["java"], environment: properties)))
        XCTAssertFalse(MindustryProcessArguments.matches(process(["java"] + properties, padding: 9)))
        var truncated = process(["java"] + properties)
        truncated.removeLast()
        XCTAssertFalse(MindustryProcessArguments.matches(truncated))
        XCTAssertFalse(MindustryProcessArguments.matches(Data()))
        XCTAssertFalse(MindustryProcessArguments.matches(Data(repeating: 0, count: 1_048_577)))
        var badCount = process(["java"] + properties)
        badCount.replaceSubrange(0..<4, with: [255, 255, 255, 255])
        XCTAssertFalse(MindustryProcessArguments.matches(badCount))
        var invalidUTF8 = process(["java"] + properties)
        invalidUTF8.insert(255, at: invalidUTF8.count - 1)
        XCTAssertFalse(MindustryProcessArguments.matches(invalidUTF8))
        XCTAssertFalse(MinecraftProcessArguments.matches(process(["java"] + properties)))
    }

    func testMindustryNormalizationOnlyIdentifiesJava() {
        XCTAssertEqual(MindustryProcessArguments.normalizedBundleID(nil, executable: "java", mindustryArguments: true), "java:mindustry-client")
        XCTAssertEqual(MindustryProcessArguments.normalizedBundleID(nil, executable: "java", mindustryArguments: false), "process:java")
        XCTAssertEqual(MindustryProcessArguments.normalizedBundleID("mindustry.mac", executable: "Mindustry", mindustryArguments: false), "mindustry.mac")
        XCTAssertEqual(MindustryProcessArguments.normalizedBundleID("other.app", executable: "other", mindustryArguments: true), "other.app")
        XCTAssertNil(MindustryProcessArguments.normalizedBundleID("com.softmax.app", executable: "java", mindustryArguments: true))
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
