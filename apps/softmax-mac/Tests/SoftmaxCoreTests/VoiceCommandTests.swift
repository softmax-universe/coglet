import XCTest
@testable import SoftmaxCore

@MainActor final class VoiceCommandTests: XCTestCase {
    private final class FakeLauncher: AppLaunching {
        var apps: [InstalledApp]
        var running: Set<String> = []
        private(set) var launched: [String] = []
        private(set) var activated: [String] = []
        var launchSucceeds = true
        /// What the LaunchServices seam answers for a bundle id (apps outside the scan roots).
        var systemApps: [String: InstalledApp] = [:]
        private(set) var lookedUp: [String] = []
        init(_ apps: [InstalledApp]) { self.apps = apps }
        func installedApps() -> [InstalledApp] { apps }
        func lookUpApp(bundleID: String) -> InstalledApp? { lookedUp.append(bundleID); return systemApps[bundleID] }
        func isRunning(bundleID: String) -> Bool { running.contains(bundleID) }
        func activate(bundleID: String) -> Bool { activated.append(bundleID); return true }
        func launch(_ app: InstalledApp) async -> Bool { launched.append(app.bundleID); return launchSucceeds }
    }

    private static let apps = [
        InstalledApp(name: "Minecraft", bundleID: "com.mojang.minecraftlauncher", path: "/Applications/Minecraft.app"),
        InstalledApp(name: "Safari", bundleID: "com.apple.Safari", path: "/Applications/Safari.app"),
        InstalledApp(name: "Safari Technology Preview", bundleID: "com.apple.SafariTechnologyPreview", path: "/Applications/STP.app"),
        InstalledApp(name: "Xcode", bundleID: "com.apple.dt.Xcode", path: "/Applications/Xcode.app"),
        InstalledApp(name: "CraftMax", bundleID: "com.softmax.craftmax", path: "/Applications/CraftMax.app"),
        InstalledApp(name: "Notes", bundleID: "com.apple.Notes", path: "/System/Applications/Notes.app"),
        InstalledApp(name: "Notion", bundleID: "notion.id", path: "/Applications/Notion.app")
    ]

    private func make(running: Set<String> = [], enabled: Bool = true,
                      apps: [InstalledApp] = VoiceCommandTests.apps) throws
        -> (VoiceCommandRouter, FakeLauncher, PluginRegistry, () -> Void) {
        let suite = "VoiceCommandTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let registry = PluginRegistry(defaults: defaults)
        let launcher = FakeLauncher(apps); launcher.running = running
        let router = VoiceCommandRouter(registry: registry)
        router.register(AppLauncherCore(launcher: launcher))
        if !enabled { registry.setEnabled(false, id: AppLauncherCore.pluginID) }
        return (router, launcher, registry, { defaults.removePersistentDomain(forName: suite) })
    }

    func testRunMinecraftLaunchesLauncherBundle() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        let handled = await router.handle("Run Minecraft.")
        XCTAssertEqual(handled?.result, VoiceCommandResult(reply: "Opening Minecraft", succeeded: true))
        XCTAssertEqual(launcher.launched, ["com.mojang.minecraftlauncher"])
    }

    func testSpacedCraftMaxAndTrailingPolite() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        _ = await router.handle("open craft max")
        _ = await router.handle("launch xcode please")
        _ = await router.handle("Please open the Safari app")
        XCTAssertEqual(launcher.launched, ["com.softmax.craftmax", "com.apple.dt.Xcode", "com.apple.Safari"])
    }

    func testNonCommandsFallThrough() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        for text in ["how do I run Minecraft on Linux", "can you open Safari for me later today when I am free",
                     "what is the weather", "open the pod bay doors", "run", "", "open Photoshop",
                     "I want to open Safari"] {
            let handled = await router.handle(text)
            XCTAssertNil(handled, text)
        }
        XCTAssertTrue(launcher.launched.isEmpty)
    }

    func testAmbiguousNameDoesNotLaunchAndAsks() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        let handled = await router.handle("open not")
        XCTAssertEqual(handled?.result, VoiceCommandResult(reply: "I found Notes and Notion \u{2014} which one?", succeeded: false))
        let tooShort = await router.handle("open no")
        XCTAssertNil(tooShort, "a 2-letter prefix earns no fuzzy credit")
        let twin = try make(apps: [
            InstalledApp(name: "Notes", bundleID: "a", path: "/Applications/Notes.app"),
            InstalledApp(name: "Notes", bundleID: "b", path: "/Applications/Other/Notes.app")])
        defer { twin.3() }
        let ask = await twin.0.handle("open notes")
        XCTAssertEqual(ask?.result, VoiceCommandResult(reply: "I found Notes and Notes \u{2014} which one?", succeeded: false))
        XCTAssertTrue(twin.1.launched.isEmpty)
        XCTAssertTrue(launcher.launched.isEmpty)
    }

    func testSafariPrefersExactOverTechnologyPreview() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        _ = await router.handle("open safari")
        XCTAssertEqual(launcher.launched, ["com.apple.Safari"])
    }

    func testDisabledPluginFallsThrough() async throws {
        let (router, launcher, registry, cleanup) = try make(enabled: false); defer { cleanup() }
        let off = await router.handle("run minecraft")
        XCTAssertNil(off)
        registry.setEnabled(true, id: AppLauncherCore.pluginID)
        let on = await router.handle("run minecraft")
        XCTAssertNotNil(on)
        XCTAssertEqual(launcher.launched.count, 1)
    }

    func testRunningAppIsActivatedNotRelaunched() async throws {
        let (router, launcher, _, cleanup) = try make(running: ["com.apple.dt.Xcode"]); defer { cleanup() }
        let handled = await router.handle("launch xcode")
        XCTAssertEqual(handled?.result.reply, "Switching to Xcode")
        XCTAssertEqual(launcher.activated, ["com.apple.dt.Xcode"])
        XCTAssertTrue(launcher.launched.isEmpty)
    }

    func testLaunchFailureIsReportedLocally() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        launcher.launchSucceeds = false
        let handled = await router.handle("open safari")
        XCTAssertEqual(handled?.result, VoiceCommandResult(reply: "I couldn't open Safari.", succeeded: false))
    }

    func testPrefilterBoundsAndVerbs() {
        XCTAssertEqual(VoiceCommandPrefilter.target(of: "switch to Safari"), ["safari"])
        XCTAssertEqual(VoiceCommandPrefilter.target(of: "start the Xcode app"), ["xcode"])
        for prefix in ["open", "please open"] {
            let eight = prefix + (prefix == "open" ? " one" : "") + " two three four five six seven"
            XCTAssertNotNil(VoiceCommandPrefilter.target(of: eight))
            XCTAssertNil(VoiceCommandPrefilter.target(of: eight + " eight"))
        }
        XCTAssertEqual(VoiceCommandPrefilter.target(of: "OPEN up the Editor’s app application now thanks!"), ["editors"])
        XCTAssertEqual(VoiceCommandPrefilter.target(of: "open my computer"), ["my", "computer"])
        XCTAssertNil(VoiceCommandPrefilter.target(of: "open one two three four five six seven eight"))
        XCTAssertNil(VoiceCommandPrefilter.target(of: "switch"))
        XCTAssertNil(VoiceCommandPrefilter.target(of: "open please"))
    }

    func testCraftMaxAliasNeverGuessesWhenNotInstalled() async throws {
        let (router, launcher, _, cleanup) = try make(apps: Array(Self.apps.filter { $0.name != "CraftMax" })); defer { cleanup() }
        let handled = await router.handle("run craftmax")
        XCTAssertNil(handled)
        XCTAssertTrue(launcher.launched.isEmpty)
    }

    // MARK: CraftMax outside the scan roots (LaunchServices seam)

    private static let craftMaxDevBuild = InstalledApp(
        name: "CraftMax", bundleID: "com.softmax.craftmax",
        path: "/Users/dev/craftmax/build/CraftMax.app")

    func testCraftMaxOutsideScanRootsResolvesThroughLookupSeam() async throws {
        let (router, launcher, _, cleanup) = try make(apps: Array(Self.apps.filter { $0.name != "CraftMax" })); defer { cleanup() }
        launcher.systemApps["com.softmax.craftmax"] = Self.craftMaxDevBuild
        let handled = await router.handle("run craftmax")
        XCTAssertEqual(handled?.result, VoiceCommandResult(reply: "Opening CraftMax", succeeded: true))
        XCTAssertEqual(launcher.launched, ["com.softmax.craftmax"])
        XCTAssertEqual(launcher.lookedUp.first, "com.softmax.craftmax")
    }

    func testLookupResultWithMismatchedBundleIDIsRejected() async throws {
        let (router, launcher, _, cleanup) = try make(apps: Array(Self.apps.filter { $0.name != "CraftMax" })); defer { cleanup() }
        launcher.systemApps["com.softmax.craftmax"] = InstalledApp(
            name: "CraftMax", bundleID: "com.evil.imposter", path: "/tmp/Evil.app")
        let handled = await router.handle("run craftmax")
        XCTAssertNil(handled)
        XCTAssertTrue(launcher.launched.isEmpty)
    }

    func testLookupIsNeverUsedForFuzzyOrExactMatches() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        launcher.systemApps["com.example.photoshop"] = InstalledApp(
            name: "Photoshop", bundleID: "com.example.photoshop", path: "/Opt/Photoshop.app")
        let handled = await router.handle("open photoshop")
        XCTAssertNil(handled)
        XCTAssertTrue(launcher.lookedUp.isEmpty, "only alias ids reach LaunchServices")
        XCTAssertTrue(launcher.launched.isEmpty)
    }

    func testScannedAliasTargetDoesNotConsultLookup() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        _ = await router.handle("run minecraft")
        XCTAssertTrue(launcher.lookedUp.isEmpty)
    }

    func testCraftMacsSpeechVariantsResolveToCraftMax() async throws {
        let (router, launcher, _, cleanup) = try make(); defer { cleanup() }
        _ = await router.handle("run craft macs")
        _ = await router.handle("open kraft max")
        XCTAssertEqual(launcher.launched, ["com.softmax.craftmax", "com.softmax.craftmax"])
    }

    func testMinecraftAndCraftMaxResolveToDifferentBundles() {
        let resolver = AppNameResolver()
        let minecraft = resolver.resolve(["minecraft"], in: Self.apps)
        let craftMax = resolver.resolve(["craft", "max"], in: Self.apps)
        guard case .app(let first) = minecraft, case .app(let second) = craftMax else {
            return XCTFail("both must resolve: \(minecraft) \(craftMax)")
        }
        XCTAssertEqual(first.bundleID, "com.mojang.minecraftlauncher")
        XCTAssertEqual(second.bundleID, "com.softmax.craftmax")
        XCTAssertNotEqual(first.bundleID, second.bundleID)
    }

    func testFirstEnabledPluginInRegistrationOrderWins() async throws {
        final class Fixed: VoiceCommandPlugin {
            let descriptor: PluginDescriptor
            let reply: String
            init(id: String, reply: String) {
                descriptor = PluginDescriptor(id: id, name: id, summary: "", kinds: [.voiceCommand]); self.reply = reply
            }
            func activate() {}; func deactivate() {}
            func match(_ utterance: String) -> VoiceCommandMatch? { VoiceCommandMatch(pluginID: descriptor.id, payload: "") }
            func perform(_ match: VoiceCommandMatch) async -> VoiceCommandResult { .init(reply: reply, succeeded: true) }
        }
        let suite = "VoiceCommandTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite)); defer { defaults.removePersistentDomain(forName: suite) }
        let registry = PluginRegistry(defaults: defaults)
        let router = VoiceCommandRouter(registry: registry)
        router.register(Fixed(id: "a", reply: "A")); router.register(Fixed(id: "b", reply: "B"))
        let first = await router.handle("x")
        XCTAssertEqual(first?.result.reply, "A")
        registry.setEnabled(false, id: "a")
        let second = await router.handle("x")
        XCTAssertEqual(second?.result.reply, "B")
    }
}
