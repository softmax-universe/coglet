import Foundation
import XCTest
@testable import SoftmaxCore

final class SteamAppInventoryTests: XCTestCase {
    func testDefaultAndSecondLibraryAndBoundedBundleSearch() throws {
        let home = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: home) }
        let steam = home.appendingPathComponent("Library/Application Support/Steam")
        let second = home.appendingPathComponent("Other Library")
        func write(_ text: String, _ url: URL) throws {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(text.utf8).write(to: url)
        }
        func install(_ root: URL, _ id: String, _ name: String) throws {
            try write("\"AppState\" { \"appid\" \"\(id)\" \"name\" \"\(name)\" \"installdir\" \"\(name)\" }",
                      root.appendingPathComponent("steamapps/appmanifest_\(id).acf"))
            try write("""
                <?xml version="1.0" encoding="UTF-8"?>
                <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
                <plist version="1.0"><dict><key>CFBundleIdentifier</key><string>test.\(name)</string>
                <key>CFBundleName</key><string>\(name)</string></dict></plist>
                """, root.appendingPathComponent("steamapps/common/\(name)/\(name).app/Contents/Info.plist"))
        }
        try write("\"libraryfolders\" { \"0\" { \"path\" \"\(steam.path)\" } \"1\" { \"path\" \"\(second.path)\" } }",
                  steam.appendingPathComponent("steamapps/libraryfolders.vdf"))
        try install(steam, "123", "Mindustry")
        try install(second, "456", "OtherGame")
        let apps = SteamAppInventory.scan(home: home)
        XCTAssertEqual(Set(apps.map(\.name)), ["Mindustry", "OtherGame"])
        XCTAssertEqual(apps.first(where: { $0.name == "Mindustry" })?.steamAppID, "123")
        XCTAssertEqual(AppNameResolver().resolve(["mindustry"], in: apps), .app(apps.first(where: { $0.name == "Mindustry" })!))
        try write("\"appid\" \"789\" \"installdir\" \"../escape\"", steam.appendingPathComponent("steamapps/appmanifest_789.acf"))
        XCTAssertEqual(SteamAppInventory.scan(home: home).count, 2)
    }

    func testEnumerationStopsBeforeRequestingAnEntryBeyondTheBudget() {
        for limit in [0, 256, 4096] {
            var requests = 0
            let entries = SteamAppInventory.boundedEntries(limit: limit) {
                requests += 1
                XCTAssertLessThanOrEqual(requests, limit)
                return URL(fileURLWithPath: "/large-assets/\(requests)")
            }
            XCTAssertEqual(entries.count, limit)
            XCTAssertEqual(requests, limit)
        }
    }

    func testLargeDirectoryEnumerationIsNonrecursiveAndBounded() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        for index in 0..<600 {
            try FileManager.default.createDirectory(at: root.appendingPathComponent("asset-\(index)/nested"),
                                                    withIntermediateDirectories: true)
        }
        let entries = SteamAppInventory.children(in: root, limit: 256)
        XCTAssertEqual(entries.count, 256)
        XCTAssertTrue(entries.allSatisfy { $0.deletingLastPathComponent().standardizedFileURL.path == root.standardizedFileURL.path })
    }

    func testVDFEscapesAndLegacyLibraries() {
        let fields = SteamAppInventory.pairs(#""libraryfolders" { "1" "/Volumes/Games" "2" { "path" "/Volumes/With \"quote\"" } }"#)
        XCTAssertTrue(fields.contains(where: { $0 == ("1", "/Volumes/Games") }))
        XCTAssertTrue(fields.contains(where: { $0 == ("path", "/Volumes/With \"quote\"") }))

    }

    @MainActor func testErrorsAndExplanations() async throws {
        final class Launcher: AppLaunching {
            var outcome: AppLaunchOutcome = .failed
            var calls = 0
            func installedApps() -> [InstalledApp] {
                [InstalledApp(name: "Mindustry", bundleID: "test.game", path: "/game.app"),
                 InstalledApp(name: "Editor One", bundleID: "test.one", path: "/one.app"),
                 InstalledApp(name: "Editor Two", bundleID: "test.two", path: "/two.app")]
            }
            func isRunning(bundleID: String) -> Bool { false }
            func activate(bundleID: String) -> Bool { false }
            func launch(_ app: InstalledApp) async -> Bool { false }
            func launchOutcome(_ app: InstalledApp) async -> AppLaunchOutcome { calls += 1; return outcome }
        }
        let launcher = Launcher()
        let tools = AppLauncherCore.toolSet(launcher: { launcher }, resolver: AppNameResolver())
        let tool = tools.tools[0]
        let missing = try await tool.perform(["name": "Mndustry"])
        XCTAssertEqual(missing["error"] as? String, "NotFound")
        XCTAssertEqual(missing["message"] as? String, AppLaunchOutcome.notFound.explanation)
        XCTAssertEqual((missing["candidates"] as? [String])?.first, "Mindustry")
        let multiple = try await tool.perform(["name": "Editor"])
        XCTAssertEqual(multiple["error"] as? String, "Ambiguous")
        XCTAssertTrue((multiple["message"] as? String)?.contains("nothing was launched") == true)
        XCTAssertEqual(launcher.calls, 0)
        let core = AppLauncherCore(launcher: launcher)
        let match = core.match("launch Mindustry")!
        for outcome in [AppLaunchOutcome.blocked, .failed, .notFound] {
            launcher.outcome = outcome
            let answer = try await tool.perform(["name": "Mindustry"])
            XCTAssertEqual(answer["error"] as? String, outcome.error)
            XCTAssertEqual(answer["message"] as? String, outcome.explanation)
            let result = await core.perform(match)
            XCTAssertFalse(result.succeeded)
            XCTAssertEqual(result.reply, outcome.explanation)
        }
        XCTAssertEqual(AppLaunchOutcome.notFound.error, "NotFound")
        XCTAssertTrue(AppLaunchOutcome.notFound.explanation.contains("No launch was requested from macOS"))
        XCTAssertEqual(AppLaunchOutcome.blocked.error, "Blocked")
        XCTAssertTrue(AppLaunchOutcome.blocked.explanation.hasPrefix("macOS blocked"))
        XCTAssertEqual(AppLaunchOutcome.failed.error, "FailedToStart")
        XCTAssertTrue(AppLaunchOutcome.failed.explanation.contains("app was found"))
        XCTAssertEqual(AppLaunchOutcome.failure(NSError(domain: NSPOSIXErrorDomain, code: 13)), .blocked)
        XCTAssertEqual(AppLaunchOutcome.failure(NSError(domain: NSOSStatusErrorDomain, code: -1)), .failed)
        XCTAssertEqual(AppNameResolver().suggestions(for: "Mindustri", in: launcher.installedApps()).first, "Mindustry")
        let ambiguous = await core.perform(core.match("launch Editor")!)
        XCTAssertTrue(ambiguous.reply.contains("which one?"))
    }
}
