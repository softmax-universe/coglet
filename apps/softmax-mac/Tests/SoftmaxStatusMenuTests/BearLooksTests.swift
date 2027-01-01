import AppKit
import SwiftUI
import XCTest
import FaceMac
import Metal
import BabybearFace
import SoftmaxAppSurface
import SoftmaxCore
import CogletTypes
@testable import BearKit
@testable import Softmax

@MainActor private final class FakeBears: BearAvatarProvider {
    let bears: Set<String> = ["bramble"]
    let schemes: Set<String> = ["original", "panda"]
    let behaviours: Set<String> = ["idle", "speaking", "happy"]
    var thumbnailSchemes: [String] = []
    var thumbnailsAvailable = true
    func thumbnail(bear: String, scheme: String) -> CGImage? {
        thumbnailSchemes.append(scheme)
        guard thumbnailsAvailable else { return nil }
        return CGContext(data: nil, width: 8, height: 8, bitsPerComponent: 8, bytesPerRow: 32,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)?.makeImage()
    }
    var loads = true
    var drawn: [BearAvatarInput] = []
    func view(_ input: BearAvatarInput, fallback: @escaping () -> AnyView) -> AnyView? {
        drawn.append(input)
        return loads ? AnyView(Color.clear) : nil
    }
}

@MainActor private final class BearTestDevice: FacePlaybackDevice {
    var renderedFrames: Int64 = 0
    var onOutputChange: (@MainActor () -> Void)?
    var scheduled = 0, stopped = 0
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws { scheduled += 1 }
    func stop() { stopped += 1 }
    func flush() { stopped += 1 }
}

@MainActor
final class BearLooksTests: XCTestCase {
    private let suite = "BearLooksTests.\(UUID().uuidString)"
    private func preferences() throws -> BearPreferences {
        BearPreferences(defaults: try XCTUnwrap(UserDefaults(suiteName: suite)))
    }
    private func forget() { UserDefaults.standard.removePersistentDomain(forName: suite) }

    func testNativePickerChoicesEnterConditionalSyncAndRemoteReceiveDoesNot() throws {
        defer { forget() }
        let saved = try preferences()
        let looks = BearLooks(preferences: saved, provider: FakeBears())
        let sync = saved.appearanceSync
        sync.bind(owner: "fixture-account")
        var remote = BearAppearance(avatar: "bramble", colors: "original", outfit: "future-coat")
        remote.explicit = false; remote.revision = 0
        _ = sync.read(remote, owner: "fixture-account", generation: sync.generation)
        var picks = 0
        looks.onLocalChoice = { picks += 1 }
        looks.receive(remote)
        XCTAssertEqual(picks, 0, "a download is not a local choice")
        XCTAssertFalse(sync.hasPendingChoice)
        looks.scheme = "panda"
        XCTAssertEqual(picks, 1)
        let change = try XCTUnwrap(sync.read(remote, owner: "fixture-account", generation: sync.generation))
        XCTAssertEqual(change.colors, "panda")
        XCTAssertNil(change.avatar)
        remote.colors = "panda"; remote.explicit = true; remote.revision = 1
        sync.finish(remote, conflict: false, owner: "fixture-account", generation: sync.generation)
        looks.receive(remote)
        XCTAssertFalse(sync.hasPendingChoice)
        XCTAssertEqual(looks.scheme, "panda")
        XCTAssertEqual(saved.appearanceCache.saved?.outfit, "future-coat")
    }

    func testAccountBindRestoresPendingPickerAndAvatarBeforeReadWithoutAnotherEdit() throws {
        defer { forget() }
        let saved = try preferences()
        let provider = FakeBears()
        let looks = BearLooks(preferences: saved, provider: provider)
        let sync = saved.appearanceSync
        looks.bindAppearance(owner: "a")
        looks.bear = "bramble"
        looks.scheme = "panda"
        looks.bindAppearance(owner: "b")
        var remote = BearAppearance(avatar: "classic", colors: "original")
        remote.explicit = true; remote.revision = 4
        _ = sync.read(remote, owner: "b", generation: sync.generation)
        looks.receive(remote)
        XCTAssertEqual(looks.bear, "classic")
        XCTAssertFalse(sync.hasPendingChoice)

        // The reader uses this same bind before awaiting its network read.
        looks.bindAppearance(owner: "a")
        let restoredGeneration = sync.generation
        XCTAssertEqual(looks.bear, "bramble")
        XCTAssertEqual(looks.scheme, "panda")
        XCTAssertEqual(saved.bear, looks.bear)
        XCTAssertEqual(saved.scheme, looks.scheme)
        XCTAssertTrue(sync.hasPendingChoice)
        XCTAssertNotNil(looks.avatar(behaviour: "idle", intensity: 1, mouth: 0, still: true, visible: true))
        XCTAssertEqual(provider.drawn.last?.bear, "bramble")
        XCTAssertEqual(provider.drawn.last?.scheme, "panda")
        XCTAssertNil(sync.read(remote, owner: "a", generation: restoredGeneration), "explicit conflict stays blocked")
        XCTAssertEqual(sync.generation, restoredGeneration, "display refresh is not a new edit")
        XCTAssertEqual(looks.bear, "bramble")
        XCTAssertEqual(looks.scheme, "panda")
        looks.scheme = "original"
        let change = try XCTUnwrap(sync.read(remote, owner: "a", generation: sync.generation))
        XCTAssertEqual(change.avatar, looks.bear)
        XCTAssertEqual(change.colors, looks.scheme)
    }

    func testDirtyAccountSwitchToCleanAccountDisplaysOlderServerLook() throws {
        defer { forget() }
        let saved = try preferences()
        let looks = BearLooks(preferences: saved, provider: FakeBears())
        let sync = saved.appearanceSync
        looks.bindAppearance(owner: "a")
        let aRemote = BearAppearance(avatar: "classic", colors: "original")
        _ = sync.read(aRemote, owner: "a", generation: sync.generation)
        looks.receive(aRemote)
        looks.bear = "bramble"
        XCTAssertTrue(saved.appearanceCache.hasLocalChoice)

        looks.bindAppearance(owner: "b")
        XCTAssertFalse(sync.hasPendingChoice)
        XCTAssertFalse(saved.appearanceCache.hasLocalChoice)
        let bRemote = BearAppearance(avatar: "bramble", colors: "panda")
        _ = sync.read(bRemote, owner: "b", generation: sync.generation)
        let cachedB = try XCTUnwrap(saved.appearanceCache.saved)
        looks.receive(cachedB)
        XCTAssertEqual(looks.bear, "bramble")
        XCTAssertEqual(looks.scheme, "panda")
    }

    func testNothingIsOfferedOrChangedUntilABearIsBundled() throws {
        defer { forget() }
        let saved = try preferences()
        saved.bear = "bramble"; saved.scheme = "panda"
        let looks = BearLooks(preferences: saved, provider: nil)
        XCTAssertFalse(looks.offered)
        XCTAssertEqual(looks.bear, "classic"); XCTAssertEqual(looks.scheme, "original")
        XCTAssertNil(looks.avatar(behaviour: "idle", intensity: 1, mouth: 0, still: false, visible: true))
        XCTAssertEqual(saved.bear, "bramble", "the choice survives a build without that bear")

        let model = ShellModel(testing: true)
        model.bears = looks
        let face = FacePanelController(shell: model)
        let button = try XCTUnwrap(face.panel.contentView as? OrbButton)
        XCTAssertFalse(try XCTUnwrap(button.contextMenu?()).items.contains { $0.submenu != nil })
        XCTAssertFalse(SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: {}, about: {})
            .contains { $0.id.hasPrefix("next-bear") })
    }

    func testSettingsAvatarTilesRegisterWithoutInvalidSelectionWires() async throws {
        defer { forget() }
        let model = ShellModel(testing: true)
        model.bears = BearLooks(preferences: try preferences(), provider: FakeBears())
        model.selectedTab = .avatar
        // This isolated host has no AppDelegate to install window ownership.
        // Match the real Settings owner; mounting tiles alone grants no route.
        model.appSurfaceRoute = { $0 == "settings" ? model.selectedTab.route : nil }
        model.appInteractionAllowed = { $0 == "settings" }
        defer { model.appSurfaceRoute = nil; model.appInteractionAllowed = nil }
        let host = NSHostingView(rootView: AvatarSettings(looks: model.bears, model: model))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 1000),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        window.orderFront(nil)
        host.layoutSubtreeIfNeeded()
        // Yield the MainActor so SwiftUI can mount and refresh registrations.
        // A nested RunLoop does not settle SwiftUI's actor-scheduled updates.
        func waitForEnabled(_ id: String, _ enabled: Bool = true) async throws {
            for _ in 0..<100 {
                if model.appControls.registrationInventory().contains(where: { $0.id == id && $0.enabled == enabled }) { return }
                try await Task.sleep(for: .milliseconds(20))
            }
            XCTFail("Control did not become enabled: \(id)")
            throw ControlRegistryFailure.unavailable
        }
        try await waitForEnabled("settings.avatar.bear.bramble")
        try await waitForEnabled("settings.avatar.local_pack.choose")
        let choosePack = try XCTUnwrap(model.appControls.registrationInventory().first {
            $0.id == "settings.avatar.local_pack.choose"
        })
        XCTAssertTrue(choosePack.sensitive, "local folder selection must not become guest authority")
        let chooseArgs = CBORValue.map([.init("window", .text("settings")),
            .init("control", .text(choosePack.id)), .init("verb", .text("press"))])
        XCTAssertThrowsError(try model.appControls.prepare(chooseArgs, sensitive: false))
        let chooseRequest = try model.appControls.prepare(chooseArgs, sensitive: true)
        XCTAssertThrowsError(try model.appControls.perform(chooseRequest, authorized: { true })) {
            XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
        }
        XCTAssertNil(model.bears.localPack, "even an authorized adapter press cannot select a folder")
        XCTAssertFalse(model.appControlRegistrationFailed)
        let entries = model.appControls.registrationInventory()
        XCTAssertTrue(entries.contains { $0.id == "settings.avatar.bear.classic" })
        XCTAssertTrue(entries.contains { $0.id == "settings.avatar.colors.panda" })
        XCTAssertFalse(entries.contains { $0.route == "general" })
        // rawValue is the sidebar title ("Avatar"), not the wire route ("avatar").
        XCTAssertEqual(model.appSurfaceRoute?("settings"), "avatar")
        func press(_ id: String) throws {
            let args = CBORValue.map([.init("window", .text("settings")),
                .init("control", .text(id)), .init("verb", .text("press"))])
            do {
                let request = try model.appControls.prepare(args, sensitive: false)
                try model.appControls.perform(request, authorized: { true })
            } catch {
                let entry = model.appControls.registrationInventory().first { $0.id == id }
                print("Avatar press \(id): \(error); route=\(model.appSurfaceRoute?("settings") ?? "nil"), "
                    + "owned=\(model.appInteractionAllowed?("settings") ?? false), mount=\(String(describing: entry))")
                throw error
            }
            host.layoutSubtreeIfNeeded()
        }
        XCTAssertFalse(try XCTUnwrap(entries.first { $0.id == "settings.avatar.colors.panda" }).enabled)
        try press("settings.avatar.bear.bramble")
        XCTAssertEqual(model.bears.bear, "bramble")
        try await waitForEnabled("settings.avatar.colors.panda")
        try press("settings.avatar.colors.panda")
        XCTAssertEqual(model.bears.scheme, "panda")
        try press("settings.avatar.bear.classic")
        XCTAssertFalse(model.bears.schemeApplies)
        try await waitForEnabled("settings.avatar.colors.original", false)
        XCTAssertThrowsError(try press("settings.avatar.colors.original"))
        XCTAssertEqual(model.bears.scheme, "panda")
        model.selectedTab = .general
        XCTAssertThrowsError(try press("settings.avatar.bear.bramble"))
        XCTAssertEqual(model.bears.bear, "classic")
        model.selectedTab = .avatar
        model.appInteractionAllowed = nil
        XCTAssertThrowsError(try press("settings.avatar.bear.bramble"))
        XCTAssertEqual(model.bears.bear, "classic", "unowned windows remain unavailable")
    }

    func testGridRastersAreCachedUntilColorsChangeAndNeverMountLiveViews() async throws {
        defer { forget() }
        let provider = FakeBears()
        let looks = BearLooks(preferences: try preferences(), provider: provider)
        let pictures = AvatarPictures()
        pictures.load(looks: looks)
        XCTAssertEqual(Set(pictures.images.keys), ["classic", "bramble"])
        let preview = try XCTUnwrap(pictures.classicPreview)
        XCTAssertFalse(preview === pictures.images["classic"], "preview omits the tile's floating shadow")
        pictures.load(looks: looks)
        XCTAssertTrue(preview === pictures.classicPreview, "palette changes need no classic preview redraw")
        looks.bear = "bramble"
        pictures.load(looks: looks)
        XCTAssertEqual(provider.thumbnailSchemes, ["original"])
        looks.scheme = "panda"
        pictures.load(looks: looks)
        XCTAssertEqual(provider.thumbnailSchemes, ["original", "panda"])
        XCTAssertTrue(provider.drawn.isEmpty, "tiles never ask for a live provider view")
    }

    func testClassicPreviewHasTransparentCornersInsteadOfFaceBackdrop() throws {
        defer { forget() }
        let looks = BearLooks(preferences: try preferences(), provider: FakeBears())
        let pictures = AvatarPictures()
        pictures.load(looks: looks)
        let image = try XCTUnwrap(pictures.classicPreview)
        let context = try XCTUnwrap(CGContext(data: nil, width: image.width, height: image.height,
            bitsPerComponent: 8, bytesPerRow: image.width * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        let pixels = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
        for y in [0, image.height - 1] {
            for x in [0, image.width - 1] {
                XCTAssertEqual(pixels[(y * image.width + x) * 4 + 3], 0,
                               "Settings preview must not paint the face renderer's square backdrop")
            }
        }
        XCTAssertGreaterThan(pixels[((image.height / 2) * image.width + image.width / 2) * 4 + 3], 0,
                             "the transparent preview still contains the face")
    }

    func testFrozenAvatarPreviewUsesRasterWithoutMountingLiveProvider() async throws {
        defer { forget() }
        let provider = FakeBears()
        let model = ShellModel(testing: true)
        model.bears = BearLooks(preferences: try preferences(), provider: provider)
        model.bears.bear = "bramble"
        let host = NSHostingView(rootView: AvatarSettings(looks: model.bears, model: model)
            .environment(\.softmaxFreezeMotion, true))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 1000),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        window.orderFront(nil)
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(100))
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(provider.thumbnailSchemes, ["original"])
        XCTAssertTrue(provider.drawn.isEmpty, "capture preview must not mount a live renderer")
    }

    func testPreparedAvatarPicturesSurviveSettingsMountWithoutRenderingAgain() async throws {
        defer { forget() }
        let provider = FakeBears()
        let model = ShellModel(testing: true)
        model.bears = BearLooks(preferences: try preferences(), provider: provider)
        model.selectedTab = .avatar
        let pictures = AvatarPictures()
        pictures.load(looks: model.bears)
        let original = try XCTUnwrap(pictures.images["bramble"])
        XCTAssertEqual(provider.thumbnailSchemes, ["original"])
        let host = NSHostingView(rootView: SettingsView(model: model, avatarPictures: pictures)
            .environment(\.softmaxFreezeMotion, true))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 760, height: 540),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        window.orderFront(nil)
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(100))
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(provider.thumbnailSchemes, ["original"], "mount must reuse prepared rasters")
        XCTAssertTrue(pictures.images["bramble"] === original)
        XCTAssertTrue(provider.drawn.isEmpty)
    }

    func testMissingGridRasterDoesNotRestartLoadingOnAppearance() throws {
        defer { forget() }
        let provider = FakeBears()
        provider.thumbnailsAvailable = false
        let looks = BearLooks(preferences: try preferences(), provider: provider)
        let pictures = AvatarPictures()
        pictures.load(looks: looks)
        XCTAssertNil(pictures.images["bramble"])
        pictures.load(looks: looks)
        XCTAssertEqual(provider.thumbnailSchemes, ["original"], "missing rasters must settle as placeholders")
        looks.scheme = "panda"
        pictures.load(looks: looks)
        XCTAssertEqual(provider.thumbnailSchemes, ["original", "panda"])
    }

    func testBearAndColorsAreSavedSeparatelyAndAFailedLoadDrawsTodaysBear() throws {
        defer { forget() }
        let provider = FakeBears()
        let looks = BearLooks(preferences: try preferences(), provider: provider)
        XCTAssertTrue(looks.offered)
        XCTAssertEqual(looks.bearChoices.map(\.id), ["classic", "bramble"])
        looks.nextScheme()
        XCTAssertEqual(looks.bear, "classic")
        XCTAssertNil(looks.avatar(behaviour: "idle", intensity: 1, mouth: 0, still: false, visible: true))
        looks.nextBear()
        let reopened = BearLooks(preferences: try preferences(), provider: provider)
        XCTAssertEqual(reopened.bear, "bramble"); XCTAssertEqual(reopened.scheme, "panda")
        XCTAssertNotNil(reopened.avatar(behaviour: "sad", intensity: 0.5, mouth: 0.2, still: true, visible: true))
        XCTAssertEqual(provider.drawn.last, BearAvatarInput(bear: "bramble", scheme: "panda", behaviour: "idle",
            intensity: 0.5, mouth: 0.2, still: true, visible: true))
        provider.loads = false
        XCTAssertNil(reopened.avatar(behaviour: "happy", intensity: 1, mouth: 0, still: false, visible: true))
        XCTAssertEqual(reopened.bear, "bramble")
    }

    func testBundledRegistrySwitchesEveryBearAndEverySchemeWithoutChangingDefaults() throws {
        defer { forget() }
        let saved = try preferences()
        let provider = BundledBearProvider()
        let looks = BearLooks(preferences: saved, provider: provider)
        XCTAssertNil(saved.bear); XCTAssertNil(saved.scheme)
        XCTAssertEqual(looks.bear, "classic")
        XCTAssertEqual(looks.bearChoices, BearCatalog.bears)
        XCTAssertEqual(looks.schemeChoices, BearCatalog.schemes)
        for bear in BearCatalog.bears.dropFirst() {
            looks.nextBear()
            XCTAssertEqual(looks.bear, bear.id)
            for scheme in BearCatalog.schemes {
                looks.scheme = scheme.id
                let reopened = BearLooks(preferences: saved, provider: provider)
                XCTAssertEqual(reopened.bear, bear.id)
                XCTAssertEqual(reopened.scheme, scheme.id)
                XCTAssertNotNil(reopened.avatar(behaviour: "unknown", intensity: 1,
                    mouth: 0, still: true, visible: true))
            }
        }
        looks.bear = "bramble"; looks.scheme = "tuxedo"
        XCTAssertEqual(saved.bear, "bramble"); XCTAssertEqual(saved.scheme, "tuxedo")
    }

    func testMetalFailureLeavesTheSavedChoiceAndUsesTheClassicBranch() throws {
        defer { forget() }
        let provider = BundledBearProvider(loadAssets: { throw NSError(domain: "NoMetal", code: 1) })
        let saved = try preferences()
        saved.bear = "bramble"; saved.scheme = "tuxedo"
        let looks = BearLooks(preferences: saved, provider: provider)
        let session = BundledBearSession()
        session.update(BearAvatarInput(bear: looks.bear, scheme: looks.scheme, behaviour: "idle",
            intensity: 1, mouth: 0, still: false, visible: true), provider: provider)
        XCTAssertTrue(session.failed)
        XCTAssertNil(session.controller, "the view selects its classic branch without a controller")
        XCTAssertEqual(saved.bear, "bramble"); XCTAssertEqual(saved.scheme, "tuxedo")
    }

    func testInjectedResourceFailuresFallBackWithoutChangingPreferences() throws {
        defer { forget() }
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        let saved = try preferences()
        saved.bear = "bramble"; saved.scheme = "tuxedo"
        for resource in [BearMetalAllocator.Resource.buffer, .texture, .depth] {
            let allocator = BearMetalAllocator()
            allocator.allows = { $0 != resource }
            let provider = BundledBearProvider(loadAssets: {
                try BearAssets(folder: BearKitResources.folder, device: device, allocator: allocator)
            })
            let session = BundledBearSession()
            session.update(input("bramble", "tuxedo", "idle"), provider: provider)
            XCTAssertTrue(session.failed)
            XCTAssertNil(session.controller, "select the classic branch, not a crashed or blank live face")
            XCTAssertEqual(saved.bear, "bramble"); XCTAssertEqual(saved.scheme, "tuxedo")
        }
        // Fail after the controller is live: a palette change must reach the
        // same session failure path, leaving the newly saved choice intact.
        let allocator = BearMetalAllocator()
        let provider = BundledBearProvider(loadAssets: {
            try BearAssets(folder: BearKitResources.folder, device: device, allocator: allocator)
        })
        let session = BundledBearSession()
        session.update(input("bramble", "original", "idle"), provider: provider)
        XCTAssertNotNil(session.controller)
        allocator.allows = { $0 != .buffer }
        session.update(input("bramble", "tuxedo", "idle"), provider: provider)
        XCTAssertTrue(session.failed); XCTAssertNil(session.controller)
        XCTAssertEqual(saved.bear, "bramble"); XCTAssertEqual(saved.scheme, "tuxedo")
    }

    func testEveryBundledModelLoadsInEveryScheme() throws {
        try XCTSkipIf(MTLCreateSystemDefaultDevice() == nil, "no Metal device")
        let provider = BundledBearProvider()
        for bear in BearCatalog.bears.dropFirst() {
            let session = BundledBearSession()
            for scheme in BearCatalog.schemes {
                session.update(input(bear.id, scheme.id, "idle"), provider: provider)
                XCTAssertFalse(session.failed, "\(bear.id) \(scheme.id)")
                XCTAssertNotNil(session.controller, "\(bear.id) \(scheme.id)")
            }
        }
    }

    func testALongWaitLastsUntilTheAnswer() throws {
        try XCTSkipIf(MTLCreateSystemDefaultDevice() == nil, "no Metal device")
        let provider = BundledBearProvider(), session = BundledBearSession()
        session.update(input("bramble", "tuxedo", "thinking"), provider: provider)
        XCTAssertEqual(session.stateName, "thinking")
        session.longWait()
        session.update(input("bramble", "tuxedo", "thinking"), provider: provider)
        XCTAssertEqual(session.stateName, "long-wait")
        session.update(input("bramble", "tuxedo", "speaking"), provider: provider)
        XCTAssertEqual(session.stateName, "speaking")
        session.longWait()
        XCTAssertEqual(session.stateName, "speaking")
        session.update(input("bramble", "tuxedo", "thinking"), provider: provider)
        XCTAssertEqual(session.stateName, "thinking", "a new wait starts over")
    }

    private func input(_ bear: String, _ scheme: String, _ behaviour: String) -> BearAvatarInput {
        BearAvatarInput(bear: bear, scheme: scheme, behaviour: behaviour,
            intensity: 1, mouth: 0, still: false, visible: true)
    }

    func testConversationActivityComesBeforeMood() throws {
        let driver = LocalFaceDriver()
        try driver.setExpression("happy", intensity: 1000, durationMS: 60000)
        for (state, expected) in [(FaceState.idle, "happy"), (.thinking, "thinking"),
                                  (.listening(level: 0.3), "listening"), (.speaking(level: 0.4), "speaking")] {
            driver.setState(state)
            let presentation = BabybearPresentation(driver: driver)
            XCTAssertEqual(presentation.activity, expected)
            XCTAssertEqual(presentation.expression, "happy", "today's Babybear keeps its mood")
        }
    }

    func testSpeakingDriverPoseKeepsAnOpenMouthWithoutPlaybackCues() {
        let driver = LocalFaceDriver()
        driver.setState(.speaking(level: 0.4))
        let state = BabybearPresentation(driver: driver)
        let bear = state.floatingBear(freezeMotion: true)
        let base = BearFaceRig.pose(BearLibrary.shared.resolve(bear.expression),
                                    0.5, bear.mouth)
        XCTAssertEqual(base.mo, 0.4, accuracy: 0.0001)
        for calm in [false, true] {
            let projection = state.voicePose(cues: nil, calm: calm)
            XCTAssertFalse(projection.speaking, "no acoustic override without playback")
            let pose = projection.apply(to: base)
            XCTAssertGreaterThan(pose.mo, 0, "still and live speaking poses must articulate")
            XCTAssertEqual(pose.mo, base.mo, accuracy: 0.0001)
            XCTAssertEqual(pose.mw, base.mw, accuracy: 0.0001)
            XCTAssertEqual(pose.mouth, base.mouth)
        }
    }

    func testPlaybackCuesOverrideDriverLevelIncludingSilentGaps() throws {
        let model = ShellModel(testing: true)
        let device = BearTestDevice()
        let host = FaceHost(shell: model, playbackDevice: device)
        let token = host.speech.begin()
        let samples = Array(repeating: Float(0.1), count: 480)
            + Array(repeating: Float(0), count: 480)
        try host.speech.enqueue(PCMFrame(samples: samples, sampleRate: 24000, timestamp: 0), token: token)
        defer { host.speech.stop() }
        // Exercise the actual playback clock/cursor/onChange path, without waiting for a timer.
        device.renderedFrames = 1
        host.stepSpeechClock()
        var state = BabybearPresentation(driver: host.driver)
        XCTAssertGreaterThan(state.mouth, 0)
        for calm in [false, true] {
            XCTAssertGreaterThan(state.voicePose(cues: host.voiceCues, calm: calm).apply(to: BearPose()).mo, 0)
        }
        device.renderedFrames = 481
        host.stepSpeechClock()
        state = BabybearPresentation(driver: host.driver)
        XCTAssertEqual(state.voicePose(cues: host.voiceCues, calm: false).apply(to: BearPose()).mo, 0)
        // An explicit closed acoustic shape stays authoritative, even if the
        // driver still has a nonzero RMS level (for example at the noise floor).
        host.driver.setState(.speaking(level: 0.4))
        state = BabybearPresentation(driver: host.driver)
        XCTAssertEqual(state.voicePose(cues: VoiceCues(), calm: true).apply(to: BearPose()).mo, 0)
    }

    func testSwitchingFromTheMenuWhileSpeakingDoesNotStopTheReply() throws {
        defer { forget() }
        let model = ShellModel(testing: true)
        model.bears = BearLooks(preferences: try preferences(), provider: FakeBears())
        let device = BearTestDevice()
        let host = FaceHost(shell: model, playbackDevice: device)
        model.faceHost = host
        model.replies.voice = true
        let frame = PCMFrame(samples: Array(repeating: 0.1, count: 2400), sampleRate: 24000, timestamp: 0)
        host.hubConversation.begin("one")
        host.hubConversation.receive(.audio(turn: "one", chunk: 0, seq: 0, frames: [frame], finalAudio: false, final: false))
        XCTAssertTrue(host.speech.active)
        let stopped = device.stopped

        let face = FacePanelController(shell: model)
        let button = try XCTUnwrap(face.panel.contentView as? OrbButton)
        for (title, choice) in [("Bear", "Bramble"), ("Colors", "Panda")] {
            let menu = try XCTUnwrap(button.contextMenu?())
            let item = try XCTUnwrap(menu.item(withTitle: title)?.submenu?.item(withTitle: choice))
            _ = item.target?.perform(item.action, with: item)
        }
        XCTAssertEqual(model.bears.bear, "bramble"); XCTAssertEqual(model.bears.scheme, "panda")
        XCTAssertTrue(host.speech.active); XCTAssertEqual(device.stopped, stopped)
        XCTAssertEqual(host.hubConversation.turn, "one")
        host.hubConversation.receive(.audio(turn: "one", chunk: 0, seq: 1, frames: [frame], finalAudio: true, final: true))
        XCTAssertEqual(host.hubConversation.turn, "one")
        host.hubConversation.stop()
    }
}
