import AppKit
import CogletTypes
import SoftmaxAppSurface
import SoftmaxCore
import XCTest
@testable import Softmax

final class SoftmaxStatusMenuTests: XCTestCase {
    @MainActor
    func testStatusItemAutosavesAndSeedsFirstRunPosition() throws {
        try withPositionDefaults { defaults in
            let owner = makeStatusMenu(testing: false, defaults: defaults)
            defer { owner.removeSnapshotStatusItem() }
            XCTAssertEqual(owner.statusItem.autosaveName, "SoftmaxStatus")
            XCTAssertTrue(owner.statusItem.isVisible)
            XCTAssertEqual(defaults.object(forKey: "NSStatusItem Preferred Position SoftmaxStatus") as? Int, 0)
        }
    }

    @MainActor
    func testStatusItemPreservesUserSavedPosition() throws {
        try withPositionDefaults { defaults in
            let key = "NSStatusItem Preferred Position SoftmaxStatus"
            defaults.set(420, forKey: key)
            let owner = makeStatusMenu(testing: false, defaults: defaults)
            defer { owner.removeSnapshotStatusItem() }
            XCTAssertEqual(defaults.object(forKey: key) as? Int, 420)
        }
    }

    @MainActor
    func testTestingStatusItemDoesNotMutatePositionDefaults() throws {
        try withPositionDefaults { defaults in
            let key = "NSStatusItem Preferred Position SoftmaxStatus"
            for position in [nil, 420] as [Int?] {
                defaults.set(position, forKey: key)
                let before = defaults.dictionaryRepresentation()
                let owner = makeStatusMenu(testing: true, defaults: defaults)
                XCTAssertEqual(owner.statusItem.autosaveName, "SoftmaxStatus")
                XCTAssertEqual(defaults.dictionaryRepresentation() as NSDictionary, before as NSDictionary)
                owner.removeSnapshotStatusItem()
                XCTAssertEqual(defaults.dictionaryRepresentation() as NSDictionary, before as NSDictionary)
            }
        }
    }

    @MainActor
    private func makeStatusMenu(testing: Bool, defaults: UserDefaults) -> SoftmaxStatusMenu {
        SoftmaxStatusMenu(model: ShellModel(testing: testing), summonCoglet: {},
            settings: {}, about: {}, quit: {}, searchCommands: {}, dismissOverlay: {}, defaults: defaults)
    }

    @MainActor
    private func withPositionDefaults(_ test: (UserDefaults) -> Void) throws {
        let suite = "SoftmaxStatusMenuTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        test(defaults)
    }


    @MainActor
    func testReopenSummonsOnlyWhenNoWindowsAreVisibleOutsideTesting() {
        for testing in [false, true] {
            let delegate = AppDelegate(model: ShellModel(testing: testing))
            var summons = 0
            delegate.summonCoglet = { summons += 1 }
            for hasVisibleWindows in [true, false] {
                XCTAssertTrue(delegate.applicationShouldHandleReopen(NSApplication.shared,
                    hasVisibleWindows: hasVisibleWindows))
                XCTAssertEqual(summons, !testing && !hasVisibleWindows ? 1 : 0,
                    "testing=\(testing), hasVisibleWindows=\(hasVisibleWindows)")
            }
        }
    }

    @MainActor
    func testHealthyMenuContainsOnlyCoreActions() throws {
        try withStatusMenu(searchCommands: {}) { owner, menu, model in
            model.permissions = .init(microphone: .granted, inputMonitoring: .granted)
            owner.menuNeedsUpdate(menu)
            XCTAssertEqual(menu.items.map { $0.identifier?.rawValue }, [
                "menu.summon_coglet", "menu.separator.menu.commands",
                "menu.commands", "menu.console", "menu.settings", "menu.about", "menu.separator.menu.quit", "menu.quit"
            ])
            XCTAssertEqual(menu.items.filter { !$0.isSeparatorItem }.map(\.title),
                ["Summon Cogent", "Commands…", "Console…", "Settings…", "About Softmax", "Quit Softmax"])
            XCTAssertTrue(menu.items.filter { !$0.isSeparatorItem }.allSatisfy(\.isEnabled))
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue.hasPrefix("menu.info.") == true })
            owner.menuWillOpen(menu)
            XCTAssertEqual(model.appControls.registrationInventory().filter { $0.window == "menu_bar" }.count, 6)
        }
    }

    @MainActor
    func testConsoleSnapshotBuilderProducesValidJSONWithoutInitializingLazySubsystems() throws {
        let model = ShellModel(testing: true)
        XCTAssertFalse(model.browserBridgeActive)
        let jsonText = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model))
        XCTAssertFalse(model.browserBridgeActive, "Console snapshot must not lazily instantiate BrowserBridgeService")
        let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(jsonText.utf8)) as? [String: Any])
        XCTAssertEqual(obj["brand"] as? String, "Softmax")
        XCTAssertEqual(obj["scope"] as? String, "softmax-mac/0")
        XCTAssertNotNil(obj["root"] as? [String: Any])
        XCTAssertNotNil(obj["externals"] as? [[String: Any]])
        XCTAssertNotNil(obj["substrates"] as? [[String: Any]])
        XCTAssertNotNil(obj["edges"] as? [[String: Any]])
    }

    @MainActor
    func testPresenceTimerRemainsActiveUntilBothPresentationsClose() {
        let model = ShellModel(testing: true)
        let host = model.faceHost
        for closeConversationFirst in [false, true] {
            host.setVisible(true)
            host.setConversationVisible(true)
            XCTAssertTrue(host.renderingActive)
            if closeConversationFirst { host.setConversationVisible(false) }
            else { host.setVisible(false) }
            XCTAssertTrue(host.renderingActive)
            if closeConversationFirst { host.setVisible(false) }
            else { host.setConversationVisible(false) }
            XCTAssertFalse(host.renderingActive)
            host.setConversationVisible(true)
            XCTAssertTrue(host.renderingActive)
            host.setConversationVisible(false)
            XCTAssertFalse(host.renderingActive)
        }
    }

    @MainActor
    func testOrbAndStandaloneFaceOwnIndependentVisibility() {
        let model = ShellModel(testing: true)
        let host = model.faceHost
        host.setOrbVisible(true)
        host.setVisible(true)
        host.setVisible(false)
        XCTAssertTrue(host.renderingActive)
        XCTAssertFalse(host.visible)
        host.setOrbVisible(false)
        XCTAssertFalse(host.renderingActive)
        host.setVisible(true)
        host.setOrbVisible(true)
        host.setOrbVisible(false)
        XCTAssertTrue(host.renderingActive)
        host.setVisible(false)
        XCTAssertFalse(host.renderingActive)
    }

    @MainActor
    func testVoiceRouteAliasCanonicalizesToUnifiedConversation() {
        XCTAssertEqual(AppDelegate.canonicalAppRoute("chat", "voice"), "chat")
        XCTAssertEqual(AppDelegate.canonicalAppRoute("chat", "chat"), "chat")
        XCTAssertEqual(AppDelegate.canonicalAppRoute("face", "face"), "face")
    }

    @MainActor
    func testPaletteHasOneSummonActionForChatVoiceAndPresence() {
        var calls = 0
        let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: { calls += 1 }, about: {})
        let summon = commands.filter { $0.id == "summon-coglet" }
        XCTAssertEqual(summon.count, 1)
        XCTAssertEqual(summon.first?.title, "Summon Cogent")
        XCTAssertFalse(commands.contains { $0.title.localizedCaseInsensitiveContains("face") })
        XCTAssertFalse(commands.contains { ["chat", "voice", "face"].contains($0.id) })
        for keyword in ["cogent", "coglet", "chat", "voice", "companion"] {
            XCTAssertTrue(summon.first?.keywords.contains(keyword) == true)
        }
        summon.first?.action()
        XCTAssertEqual(calls, 1)
    }

    @MainActor
    func testActionPriorityAndHealthyOmission() {
        for attention in [false, true] {
            for permissions in [false, true] {
                for update in [false, true] {
                    let expected: MenuAction? = attention ? .attention : permissions ? .permissions : update ? .update : nil
                    XCTAssertEqual(MenuAction.resolve(needsAttention: attention, permissionsNeeded: permissions,
                        updateAvailable: update), expected)
                }
            }
        }
    }

    @MainActor
    func testPermissionsActionRoutesToPermissionsAndAttentionWins() throws {
        var settingsCalls = 0
        try withStatusMenu(searchCommands: {}, settings: { settingsCalls += 1 }) { owner, menu, model in
            model.permissions = .init(microphone: .denied, inputMonitoring: .granted)
            owner.menuNeedsUpdate(menu)
            XCTAssertEqual(menu.items.first?.title, "Permissions Needed…")
            XCTAssertTrue(try XCTUnwrap(menu.items.first).isEnabled)
            owner.menuWillOpen(menu)
            let request = try model.appControls.prepare(press("menu.permissions"), sensitive: false)
            try model.appControls.perform(request, authorized: { true })
            XCTAssertEqual(model.selectedTab, .permissions)
            XCTAssertEqual(settingsCalls, 1)
            owner.menuDidClose(menu)

            model.message = "Test attention"
            owner.menuNeedsUpdate(menu)
            XCTAssertEqual(menu.items.first?.title, "Needs Attention — Open Settings…")
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue == "menu.permissions" })
            owner.menuWillOpen(menu)
            let attention = try model.appControls.prepare(press("menu.needs_attention"), sensitive: false)
            try model.appControls.perform(attention, authorized: { true })
            XCTAssertEqual(settingsCalls, 2)
            XCTAssertThrowsError(try model.appControls.prepare(press("menu.permissions"), sensitive: false))
        }
    }

    @MainActor
    func testDismissOverlayIsConditionalAndKeepsEscapeShortcut() throws {
        try withStatusMenu(searchCommands: {}) { owner, menu, model in
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue == "menu.native.dismiss_overlay" })
            model.overlayVisible = true
            owner.menuNeedsUpdate(menu)
            let index = try XCTUnwrap(menu.items.firstIndex { $0.identifier?.rawValue == "menu.native.dismiss_overlay" })
            XCTAssertEqual(menu.items[index - 1].identifier?.rawValue, "menu.summon_coglet")
            XCTAssertEqual(menu.items[index].keyEquivalent, "\u{1b}")
            XCTAssertTrue(menu.items[index].keyEquivalentModifierMask.isEmpty)
            model.overlayVisible = false
            owner.menuNeedsUpdate(menu)
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue == "menu.native.dismiss_overlay" })
        }
    }

    @MainActor
    func testAvailableUpdatePresentsNativeUIWithoutRequiringANewCycle() {
        var calls = 0
        // An available update may still own its Sparkle session. Native menu
        // presentation must not use the adapter's new-cycle completion gate.
        UpdateController.presentAvailableUpdate(enabled: true, available: true) { calls += 1 }
        XCTAssertEqual(calls, 1)
        UpdateController.presentAvailableUpdate(enabled: false, available: true) { calls += 1 }
        UpdateController.presentAvailableUpdate(enabled: true, available: false) { calls += 1 }
        XCTAssertEqual(calls, 1)
    }

    @MainActor
    func testCommandsRegistryLabelAndInvocation() throws {
        var calls = 0
        try withStatusMenu(searchCommands: { calls += 1 }) { owner, menu, model in
            owner.menuWillOpen(menu)
            let item = try XCTUnwrap(menu.items.first { $0.identifier?.rawValue == "menu.commands" })
            XCTAssertEqual(item.title, "Commands…")
            XCTAssertEqual(item.keyEquivalent, "k")
            XCTAssertEqual(item.keyEquivalentModifierMask, .command)

            let page = try model.appControls.page(window: "menu_bar", limit: 128)
            guard case .array(let controls) = field("controls", in: page) else {
                return XCTFail("Missing menu controls")
            }
            let command = try XCTUnwrap(controls.first { field("id", in: $0) == .text("menu.commands") })
            XCTAssertEqual(field("label", in: command), .text("Commands… ⌘K"))

            let request = try model.appControls.prepare(press("menu.commands"), sensitive: false)
            try model.appControls.perform(request, authorized: { true })
            XCTAssertEqual(calls, 1)
        }
    }

    @MainActor
    func testDisabledCommandAndSensitiveQuitRefuseRegistryInvocation() throws {
        try withStatusMenu(searchCommands: { XCTFail("Disabled command invoked") },
                           quit: { XCTFail("Registry invoked native Quit") }) { owner, menu, model in
            owner.menuWillOpen(menu)
            let registry = model.appControls
            let request = try registry.prepare(press("menu.commands"), sensitive: false)
            let item = try XCTUnwrap(menu.items.first { $0.identifier?.rawValue == "menu.commands" })
            item.isEnabled = false
            XCTAssertThrowsError(try registry.perform(request, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unavailable)
            }
            XCTAssertThrowsError(try registry.prepare(press("menu.quit"), sensitive: false)) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .permissionDenied)
            }
            let quit = try registry.prepare(press("menu.quit"), sensitive: true)
            XCTAssertThrowsError(try registry.perform(quit, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
            }
        }
    }

    @MainActor
    func testCloseUnmountsControlsAndReopenRejectsStaleRequest() throws {
        var calls = 0
        try withStatusMenu(searchCommands: { calls += 1 }) { owner, menu, model in
            let registry = model.appControls
            owner.menuWillOpen(menu)
            XCTAssertTrue(model.menuBarOpen)
            let stale = try registry.prepare(press("menu.commands"), sensitive: false)
            owner.menuDidClose(menu)
            XCTAssertFalse(model.menuBarOpen)
            XCTAssertFalse(registry.registrationInventory().contains { $0.window == "menu_bar" })
            XCTAssertThrowsError(try registry.prepare(press("menu.commands"), sensitive: false)) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unavailable)
            }

            owner.menuNeedsUpdate(menu)
            owner.menuWillOpen(menu)
            XCTAssertThrowsError(try registry.perform(stale, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .conflict)
            }
            XCTAssertEqual(calls, 0)
            let fresh = try registry.prepare(press("menu.commands"), sensitive: false)
            try registry.perform(fresh, authorized: { true })
            XCTAssertEqual(calls, 1)
        }
    }

    @MainActor
    private func withStatusMenu(
        searchCommands: @escaping () -> Void, quit: @escaping () -> Void = {}, settings: @escaping () -> Void = {},
        test: (SoftmaxStatusMenu, NSMenu, ShellModel) throws -> Void
    ) throws {
        let model = ShellModel(testing: true)
        model.appSurfaceRoute = { [weak model] in $0 == "menu_bar" && model?.menuBarOpen == true ? "menu" : nil }
        model.appInteractionAllowed = { $0 == "menu_bar" }
        let owner = SoftmaxStatusMenu(model: model, summonCoglet: {},
            settings: settings, about: {}, quit: quit, searchCommands: searchCommands, dismissOverlay: {})
        defer { owner.removeSnapshotStatusItem() }
        let menu = owner.testMenu
        defer { owner.menuDidClose(menu) }
        try test(owner, menu, model)
    }

    private func press(_ id: String) -> CBORValue {
        .map([.init("control", .text(id)), .init("verb", .text("press")), .init("window", .text("menu_bar"))])
    }

    private func field(_ name: String, in value: CBORValue) -> CBORValue? {
        guard case .map(let fields) = value else { return nil }
        return fields.first { $0.key == name }?.value
    }
}
