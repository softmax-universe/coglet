import AppKit
import SwiftUI
import SoftmaxCore
import SoftmaxAppSurface
import CogletTypes
import XCTest
@testable import Softmax

final class SettingsPolicyTests: XCTestCase {
    @MainActor
    func testClosedSettingsRoutesAndAliases() {
        let aliases: [(SettingsTab, [String])] = [
            (.general, ["general", "updates"]), (.voice, ["hotkey", "audio"]),
            (.permissions, ["privacy"]), (.connections, ["hub", "coglets", "connectedapps"]),
            (.plugins, ["plugins"]), (.avatar, ["avatar"])]
        XCTAssertEqual(SettingsTab.allCases.count, 6)
        XCTAssertEqual(Set(SettingsTab.allCases.map(\.controlID)).count, 6)
        XCTAssertEqual(SettingsTab.plugins.rawValue, "Plugins")
        XCTAssertEqual(SettingsTab.plugins.symbol, "puzzlepiece.extension")
        for (tab, routes) in aliases {
            XCTAssertEqual(SettingsTab(route: tab.route), tab)
            XCTAssertNoThrow(try AppCBORCodec.validate("app-location", .map([
                .init("window", .text("settings")), .init("route", .text(tab.route))])),
                "Controls on a page can only register if the contract has its route")
            for route in routes { XCTAssertEqual(SettingsTab(route: route), tab) }
        }
        XCTAssertNil(SettingsTab(route: "unknown"))
        XCTAssertNil(SettingsTab(route: "Privacy"))
    }

    func testDiscoveredComputersHaveOneControlEachWithoutTheirHost() {
        func found(_ name: String, _ host: String) -> DiscoveredComputer { .init(name: name, host: host, origin: .bonjour) }
        let suggestions = screenSharingSuggestions(
            [found("Mac mini", "mac-mini.local"), found("Mac-mini", "Mac-Mini.local"), found("Saved", "Saved.local"), found("Other", "other.local")],
            saved: [RemoteComputer(name: "Mine", host: "saved.local")])
        XCTAssertEqual(suggestions.map(\.name), ["Mac mini", "Other"])
        let long = discoveredComputerControlID(String(repeating: "h", count: 253))
        XCTAssertLessThanOrEqual(long.utf8.count, 128)
        XCTAssertFalse(discoveredComputerControlID("mac-mini.local").contains("mac-mini"))
    }

    @MainActor
    func testPrivacyDispatcherRequestsInputMonitoringBeforeOpeningOnlyWhenNeeded() {
        for granted in [false, true] {
            var effects: [String] = []
            NativePrivacySettings.open("Privacy_ListenEvent", inputMonitoringGranted: { granted },
                openSettings: { effects.append($0.absoluteString) }, requestAccess: { effects.append("request") })
            XCTAssertEqual(effects, (granted ? [] : ["request"]) +
                ["x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"])
        }
        var effects: [String] = []
        NativePrivacySettings.open("Privacy_Microphone", inputMonitoringGranted: { XCTFail("Wrong permission queried"); return false },
            openSettings: { effects.append($0.absoluteString) }, requestAccess: { XCTFail("Wrong consent requested") })
        XCTAssertEqual(effects, ["x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"])
    }

    @MainActor
    func testSpeechPrivacyPaneOpensWithoutRequestingPermission() {
        var urls: [String] = []
        NativePrivacySettings.open("Privacy_SpeechRecognition",
            inputMonitoringGranted: { XCTFail("Wrong permission queried"); return false },
            openSettings: { urls.append($0.absoluteString) },
            requestAccess: { XCTFail("Must not request permission") })
        XCTAssertEqual(urls, ["x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition"])
    }

    @MainActor
    func testTestingModeNeverQueriesRequestsOrOpensOSPrivacy() async {
        for pane in ["Privacy_SpeechRecognition", "Privacy_ListenEvent", "Privacy_Microphone", "Privacy_Accessibility", "Privacy_ScreenCapture"] {
            NativePrivacySettings.open(pane, testing: true,
                inputMonitoringGranted: { XCTFail("Testing queried OS"); return false },
                openSettings: { _ in XCTFail("Testing opened Settings") },
                requestAccess: { XCTFail("Testing requested consent") })
        }
        let model = ShellModel(testing: true)
        let before = model.permissions
        await model.requestSettingsPermissions()
        XCTAssertFalse(model.requestingSettingsPermissions)
        XCTAssertEqual(model.permissions.microphone, before.microphone)
        XCTAssertEqual(model.permissions.inputMonitoring, before.inputMonitoring)
        XCTAssertEqual(model.runtime.state, .stopped)
        do {
            try await model.requestMicrophone(context: nil)
            XCTFail("Testing requested microphone")
        } catch { XCTAssertEqual(error as? ControlRegistryFailure, .unavailable) }
    }

    @MainActor
    func testSnapshotChildArgumentsPinDefaultsWithoutChangingParentOrPersistence() {
        let input = ["Softmax", "--ui-testing", "--design-snapshots", "/private/fixture",
                     "-talkToggle", "YES", "-textScale", "1.6", "-appearance", "Dark", "-talkToggle", "YES"]
        for scale in ["1.0", "1.6"] {
            XCTAssertEqual(DesignSnapshots.childArguments(input, scale: scale),
                ["--ui-testing", "--design-snapshots", "/private/fixture", "-appearance", "System",
                 "-textScale", "1.0", "-talkToggle", "NO", "--design-snapshot-scale", scale])
        }
        XCTAssertEqual(input.last, "YES")
    }

    @MainActor
    func testUITestingIgnoresHeadlessPreferenceAndNeverDiscoversAdapters() async {
        let defaults = UserDefaults.standard
        let old = defaults.object(forKey: "headlessRoomHost")
        defer {
            if let old { defaults.set(old, forKey: "headlessRoomHost") }
            else { defaults.removeObject(forKey: "headlessRoomHost") }
        }
        defaults.set(true, forKey: "headlessRoomHost")
        let model = ShellModel(testing: true)
        XCTAssertFalse(model.headlessRoomHost)
        XCTAssertNil(model.adapterHostSupervisor)
        model.configureExternalAdapters()
        XCTAssertNil(model.adapterHostSupervisor)
        model.configureHub()
        model.configureTalk()
        XCTAssertEqual(model.runtime.state, .stopped)
    }

    @MainActor
    func testMountedLocalOnlyControlsRefuseEvenAuthorizedGuestEffects() throws {
        let registry = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "privacy" }
        var effects = 0
        let view = Button("Native permission") { effects += 1 }
            .localOnlySetting(id: "settings.policy.fixture", registry: registry, route: "privacy",
                label: "Native permission", failure: { XCTFail("Registration failed: \($0)") })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 200),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }
        let deadline = Date().addingTimeInterval(2)
        while registry.registrationInventory().isEmpty && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.02))
        }
        XCTAssertEqual(registry.registrationInventory().count, 1)
        let args: CBORValue = .map([.init("control", .text("settings.policy.fixture")),
            .init("verb", .text("press")), .init("window", .text("settings"))])
        XCTAssertThrowsError(try registry.prepare(args, sensitive: false)) {
            XCTAssertEqual($0 as? ControlRegistryFailure, .permissionDenied)
        }
        let prepared = try registry.prepare(args, sensitive: true)
        XCTAssertThrowsError(try registry.perform(prepared, authorized: { true })) {
            XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
        }
        XCTAssertEqual(effects, 0)
    }
}
