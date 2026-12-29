import XCTest
@testable import SoftmaxCore
@testable import Softmax

/// Stands in for the folder scan. Scans off the main thread (the warm-up) can be held back.
private final class FakeScan: @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (inline: 0, background: 0)
    private let inline: [InstalledApp]
    private let background: [InstalledApp]
    let gate: DispatchSemaphore?

    init(inline: [InstalledApp], background: [InstalledApp], holdBackground: Bool = false) {
        self.inline = inline; self.background = background
        gate = holdBackground ? DispatchSemaphore(value: 0) : nil
    }

    var inlineScans: Int { lock.lock(); defer { lock.unlock() }; return counts.inline }
    var backgroundScans: Int { lock.lock(); defer { lock.unlock() }; return counts.background }

    func scan() -> [InstalledApp] {
        let main = Thread.isMainThread
        lock.lock()
        if main { counts.inline += 1 } else { counts.background += 1 }
        lock.unlock()
        if main { return inline }
        gate?.wait()
        return background
    }
}

@MainActor private final class Opened {
    var urls: [URL] = []
    var events: [String] = []
}

@MainActor
final class AppInventoryTests: XCTestCase {
    /// A minimal bundle on disk, so that the launcher's revalidation runs for real.
    private func fixtureApp() throws -> InstalledApp {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let url = root.appendingPathComponent("Quokka.app")
        let contents = url.appendingPathComponent("Contents")
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        let id = "com.example.quokka.\(UUID().uuidString)"
        let plist = try PropertyListSerialization.data(
            fromPropertyList: ["CFBundleIdentifier": id, "CFBundlePackageType": "APPL"], format: .xml, options: 0)
        try plist.write(to: contents.appendingPathComponent("Info.plist"))
        return InstalledApp(name: "Quokka", bundleID: id, path: url.path)
    }

    private func launcher(_ scan: FakeScan, _ opened: Opened) -> WorkspaceAppLauncher {
        WorkspaceAppLauncher(scan: { scan.scan() }, opener: { url in
            opened.urls.append(url); opened.events.append("open"); return true
        })
    }

    private func finishScan(_ launcher: WorkspaceAppLauncher) async throws {
        for _ in 0..<500 where launcher.isScanning { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertFalse(launcher.isScanning)
    }

    func testComputerDiscoveryReturnsWhileSteamScanIsHeldAndThenUsesCache() async throws {
        let app = try fixtureApp()
        let scan = FakeScan(inline: [], background: [app], holdBackground: true)
        defer { scan.gate?.signal() }
        let discovery = MacOSAppDiscovery(scanSteam: { scan.scan() })
        _ = discovery.snapshot()
        for _ in 0..<500 where scan.backgroundScans == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(scan.backgroundScans, 1)
        XCTAssertTrue(discovery.isScanningSteam)
        // The gate is still held: a synchronous Steam scan would hang this request.
        let held = discovery.snapshot()
        XCTAssertFalse(String(describing: held).contains(app.bundleID))
        XCTAssertEqual(scan.inlineScans, 0)
        XCTAssertEqual(scan.backgroundScans, 1)
        scan.gate?.signal()
        for _ in 0..<500 where discovery.isScanningSteam { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertFalse(discovery.isScanningSteam)
        XCTAssertTrue(String(describing: discovery.snapshot()).contains(app.bundleID))
        XCTAssertEqual(scan.backgroundScans, 1)
        XCTAssertEqual(scan.inlineScans, 0)
    }

    func testHeldSteamScanNeverDelaysAnEarlyOrdinaryApp() async throws {
        let app = try fixtureApp(), game = try fixtureApp(), opened = Opened()
        let steamGame = InstalledApp(name: "Wombat", bundleID: game.bundleID, path: game.path, steamAppID: "123")
        let steam = FakeScan(inline: [], background: [steamGame], holdBackground: true)
        defer { steam.gate?.signal(); steam.gate?.signal() }
        let model = ShellModel(testing: true)
        let shared = WorkspaceAppLauncher(scan: { [app] }, opener: { url in
            opened.urls.append(url); return true
        }, scanSteam: { steam.scan() })
        model.defaultAppLauncher = shared

        // The gate stays held: waiting for Steam anywhere on this path would hang it.
        try await model.deliverConversation("open Quokka", source: .voice, generation: model.runtime.generation)
        XCTAssertEqual(model.localReply, "Opening Quokka")
        XCTAssertEqual(opened.urls.count, 1)
        XCTAssertTrue(shared.isScanningSteam)
        XCTAssertEqual(steam.inlineScans, 0)

        let missing = await model.agentTools.perform(AppLauncherCore.launchTool, ["name": "Wombat"])
        XCTAssertEqual(missing["error"] as? String, "NotFound")
        XCTAssertEqual(missing["message"] as? String,
            "I haven't found that app, but I'm still reading your Steam libraries. Try again in a moment.")
        XCTAssertEqual(opened.urls.count, 1)

        steam.gate?.signal()
        for _ in 0..<500 where shared.isScanningSteam { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(Set(shared.installedApps().map(\.name)), ["Quokka", "Wombat"])
        XCTAssertEqual(steam.backgroundScans, 1)
        XCTAssertEqual(steam.inlineScans, 0)
    }

    func testEarlySteamGameRequestWaitsForTheFirstSteamScan() async throws {
        let game = try fixtureApp(), opened = Opened()
        let steamGame = InstalledApp(name: "Wombat", bundleID: game.bundleID, path: game.path, steamAppID: "123")
        let steam = FakeScan(inline: [], background: [steamGame], holdBackground: true)
        defer { steam.gate?.signal() }
        let model = ShellModel(testing: true)
        model.defaultAppLauncher = WorkspaceAppLauncher(scan: { [] }, opener: { url in
            opened.urls.append(url); return true
        }, scanSteam: { steam.scan() })
        // One signal for the first scan, one for the revalidation before dispatch. Sent from
        // outside the cooperative pool, because the held scan occupies one of its threads.
        DispatchQueue.global().asyncAfter(deadline: .now() + .milliseconds(100)) {
            steam.gate?.signal(); steam.gate?.signal()
        }

        let result = await model.agentTools.perform(AppLauncherCore.launchTool, ["name": "Wombat"])
        XCTAssertEqual(result["launched"] as? String, "Wombat")
        XCTAssertEqual(opened.urls.map(\.absoluteString), ["steam://rungameid/123"])
        XCTAssertEqual(steam.inlineScans, 0)
    }

    func testWarmInventoryIsSharedByVoiceAndToolLaunches() async throws {
        let app = try fixtureApp(), opened = Opened()
        let scan = FakeScan(inline: [], background: [app])
        let model = ShellModel(testing: true)
        let shared = launcher(scan, opened)
        model.defaultAppLauncher = shared
        model.warmAppInventory()
        try await finishScan(shared)

        try await model.deliverConversation("open Quokka", source: .voice, generation: model.runtime.generation)
        XCTAssertEqual(model.localReply, "Opening Quokka")
        let result = await model.agentTools.perform(AppLauncherCore.launchTool, ["name": "Quokka"])
        XCTAssertEqual(result["launched"] as? String, "Quokka")

        XCTAssertEqual(opened.urls.count, 2)
        XCTAssertEqual(scan.backgroundScans, 1)
        XCTAssertEqual(scan.inlineScans, 0, "neither path pays for a scan of its own")
    }

    func testEarlyCommandResolvesAndTheDelayedWarmUpDoesNotReplaceItsInventory() async throws {
        let app = try fixtureApp(), opened = Opened()
        let scan = FakeScan(inline: [app], background: [], holdBackground: true)
        defer { scan.gate?.signal() }
        let model = ShellModel(testing: true)
        let shared = launcher(scan, opened)
        model.defaultAppLauncher = shared

        try await model.deliverConversation("open Quokka", source: .voice, generation: model.runtime.generation)
        XCTAssertEqual(model.localReply, "Opening Quokka")
        XCTAssertEqual(opened.urls.count, 1)
        XCTAssertEqual(scan.inlineScans, 1)

        scan.gate?.signal()
        try await finishScan(shared)
        XCTAssertEqual(shared.installedApps(), [app])
        XCTAssertEqual(scan.inlineScans, 1)
    }

    func testDispatchIsReportedOnlyForARevalidatedBundleAndBeforeItIsOpened() async throws {
        let app = try fixtureApp(), opened = Opened()
        let shared = launcher(FakeScan(inline: [app], background: [app]), opened)
        let observer: @MainActor @Sendable () -> Void = { opened.events.append("dispatch") }
        let changed = InstalledApp(name: app.name, bundleID: "com.example.other", path: app.path)

        let refused = await AppLaunchDispatch.$observer.withValue(observer) { await shared.launch(changed) }
        XCTAssertFalse(refused)
        XCTAssertEqual(opened.events, [])

        let launched = await AppLaunchDispatch.$observer.withValue(observer) { await shared.launch(app) }
        XCTAssertTrue(launched)
        XCTAssertEqual(opened.events, ["dispatch", "open"])
    }

    func testSteamLaunchRevalidatesMetadataAndDispatchesOnlyTheNumericURL() async throws {
        let bundle = try fixtureApp(), opened = Opened()
        let app = InstalledApp(name: bundle.name, bundleID: bundle.bundleID, path: bundle.path, steamAppID: "123")
        let shared = WorkspaceAppLauncher(scan: { [app] }, opener: { url in
            opened.urls.append(url); opened.events.append("open"); return true
        }, scanSteam: { [app] })
        let observer: @MainActor @Sendable () -> Void = { opened.events.append("dispatch") }
        let outcome = await AppLaunchDispatch.$observer.withValue(observer) { await shared.launchOutcome(app) }
        XCTAssertEqual(outcome, .launched)
        XCTAssertEqual(opened.urls.map(\.absoluteString), ["steam://rungameid/123"])
        XCTAssertEqual(opened.events, ["dispatch", "open"])

        let failed = WorkspaceAppLauncher(scan: { [app] }, opener: { _ in false }, scanSteam: { [app] })
        let failedOutcome = await failed.launchOutcome(app)
        XCTAssertEqual(failedOutcome, .failed)
    }

    func testSteamStaleMismatchedAndInvalidRecordsNeverDispatch() async throws {
        let bundle = try fixtureApp(), opened = Opened()
        let app = InstalledApp(name: bundle.name, bundleID: bundle.bundleID, path: bundle.path, steamAppID: "123")
        let wrongID = InstalledApp(name: app.name, bundleID: app.bundleID, path: app.path, steamAppID: "456")
        let wrongBundle = InstalledApp(name: app.name, bundleID: "test.other", path: app.path, steamAppID: "123")
        let missing = InstalledApp(name: app.name, bundleID: app.bundleID, path: app.path + "/Missing.app", steamAppID: "123")
        let invalid = InstalledApp(name: app.name, bundleID: app.bundleID, path: app.path, steamAppID: "123?other")
        // Even an injected inventory cannot turn an invalid ID into a URL.
        for (candidate, inventory) in [(app, []), (wrongID, [app]), (wrongBundle, [app]),
                                       (missing, [app]), (invalid, [invalid])] {
            let shared = WorkspaceAppLauncher(scan: { [candidate] }, opener: { url in
                opened.urls.append(url); return true
            }, scanSteam: { inventory })
            let observer: @MainActor @Sendable () -> Void = { opened.events.append("dispatch") }
            let outcome = await AppLaunchDispatch.$observer.withValue(observer) { await shared.launchOutcome(candidate) }
            XCTAssertEqual(outcome, .notFound)
        }
        XCTAssertTrue(opened.urls.isEmpty)
        XCTAssertTrue(opened.events.isEmpty)
    }

    func testLaunchTimingBelongsToTheCurrentVoiceTurnOnly() async throws {
        let app = try fixtureApp(), opened = Opened()
        let model = ShellModel(testing: true)
        model.defaultAppLauncher = launcher(FakeScan(inline: [app], background: [app]), opened)
        let voice = AppRealtimeVoice(shell: model, deliver: { _ in })
        defer { voice.close() }
        model.realtimeVoice = voice
        let generation = model.runtime.generation

        voice.session.mark(.keyDown)
        try await model.deliverConversation("open Quokka", source: .text, generation: generation)
        XCTAssertNil(voice.session.timing.marks[.nativeLaunchDispatch], "typed commands are not voice turns")
        try await model.deliverConversation("open Quokka", source: .voice, generation: generation)
        XCTAssertNotNil(voice.session.timing.marks[.nativeLaunchDispatch])

        voice.session.mark(.keyDown)
        XCTAssertNil(voice.routerLaunchObserver(), "no router turn answers this voice turn")
        model.faceHost.hubConversation.begin("turn-a")
        voice.routerTurnSent("turn-a")
        let observer = voice.routerLaunchObserver()
        let result = await AppLaunchDispatch.$observer.withValue(observer) {
            await model.agentTools.perform(AppLauncherCore.launchTool, ["name": "Quokka"])
        }
        XCTAssertEqual(result["launched"] as? String, "Quokka")
        XCTAssertNotNil(voice.session.timing.marks[.nativeLaunchDispatch])
        XCTAssertFalse(voice.session.timing.diagnostics.contains("Quokka"))

        model.faceHost.hubConversation.stop()
        XCTAssertNil(voice.routerLaunchObserver(), "a stopped turn times nothing")
    }
}
