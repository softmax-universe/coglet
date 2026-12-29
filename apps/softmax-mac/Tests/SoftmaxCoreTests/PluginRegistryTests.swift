import XCTest
@testable import SoftmaxCore

@MainActor final class PluginRegistryTests: XCTestCase {
    private final class Probe: SoftmaxPlugin {
        let descriptor: PluginDescriptor
        var activations = 0, deactivations = 0
        init(id: String, enabledByDefault: Bool) {
            descriptor = PluginDescriptor(id: id, name: id, summary: "", kinds: [.voiceCommand], enabledByDefault: enabledByDefault)
        }
        func activate() { activations += 1 }
        func deactivate() { deactivations += 1 }
    }

    private final class Reports { var ids: [String] = [] }

    private func makeDefaults() throws -> (UserDefaults, () -> Void) {
        let suite = "PluginRegistryTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        return (defaults, { defaults.removePersistentDomain(forName: suite) })
    }

    func testDefaultsOnAndOff() throws {
        let (defaults, cleanup) = try makeDefaults(); defer { cleanup() }
        let registry = PluginRegistry(defaults: defaults)
        registry.register(PluginDescriptor(id: "on", name: "On", summary: "", kinds: [.surface], enabledByDefault: true))
        registry.register(PluginDescriptor(id: "off", name: "Off", summary: "", kinds: [.surface], enabledByDefault: false))
        XCTAssertTrue(registry.isEnabled("on"))
        XCTAssertFalse(registry.isEnabled("off"))
        XCTAssertFalse(registry.isEnabled("unknown"))
        XCTAssertEqual(registry.descriptors.map(\.id), ["off", "on"])
    }

    func testPersistedOverrideSurvivesRelaunch() throws {
        let (defaults, cleanup) = try makeDefaults(); defer { cleanup() }
        let first = PluginRegistry(defaults: defaults)
        first.register(PluginDescriptor(id: "on", name: "On", summary: "", kinds: [.surface], enabledByDefault: true))
        first.register(PluginDescriptor(id: "off", name: "Off", summary: "", kinds: [.surface], enabledByDefault: false))
        first.setEnabled(false, id: "on"); first.setEnabled(true, id: "off")
        XCTAssertEqual(defaults.object(forKey: "plugins.enabled.on") as? Bool, false)
        let second = PluginRegistry(defaults: defaults)
        second.register(PluginDescriptor(id: "on", name: "On", summary: "", kinds: [.surface], enabledByDefault: true))
        second.register(PluginDescriptor(id: "off", name: "Off", summary: "", kinds: [.surface], enabledByDefault: false))
        XCTAssertFalse(second.isEnabled("on"))
        XCTAssertTrue(second.isEnabled("off"))
    }

    func testExistingSystemPreferenceDoesNotGrantQuittingAndConsentPersistsSeparately() throws {
        let (defaults, cleanup) = try makeDefaults(); defer { cleanup() }
        defaults.set(true, forKey: PluginRegistry.preferenceKey(SystemVolumeCore.pluginID))
        func launch() -> PluginRegistry {
            let registry = PluginRegistry(defaults: defaults)
            registry.register(SystemVolumeCore.descriptor)
            return registry
        }
        let first = launch()
        XCTAssertTrue(first.isEnabled(SystemVolumeCore.pluginID))
        XCTAssertFalse(first.isAppQuittingEnabled)
        XCTAssertNil(defaults.object(forKey: PluginRegistry.appQuittingPreferenceKey))
        first.setEnabled(false, id: SystemVolumeCore.pluginID)
        first.setEnabled(true, id: SystemVolumeCore.pluginID)
        XCTAssertFalse(first.isAppQuittingEnabled, "Toggling volume must not imply new consent")
        first.setAppQuittingEnabled(true)
        let second = launch()
        XCTAssertTrue(second.isAppQuittingEnabled)
        second.setAppQuittingEnabled(false)
        let third = launch()
        XCTAssertFalse(third.isAppQuittingEnabled)
        XCTAssertTrue(third.isEnabled(SystemVolumeCore.pluginID), "Revocation preserves volume permission")
        third.setAppQuittingEnabled(true)
        third.setEnabled(false, id: SystemVolumeCore.pluginID)
        XCTAssertFalse(launch().isAppQuittingEnabled, "System off wins even with persisted quit consent")
    }

    func testActivationFollowsEnablement() throws {
        let (defaults, cleanup) = try makeDefaults(); defer { cleanup() }
        let registry = PluginRegistry(defaults: defaults)
        let enabled = Probe(id: "enabled", enabledByDefault: true)
        let disabled = Probe(id: "disabled", enabledByDefault: false)
        registry.register(enabled); registry.register(disabled)
        XCTAssertEqual(enabled.activations, 1)
        XCTAssertEqual(disabled.activations, 0) // disabled plugins are never activated at launch
        registry.setEnabled(true, id: "enabled") // no duplicate activation
        XCTAssertEqual(enabled.activations, 1)
        registry.setEnabled(false, id: "enabled")
        XCTAssertEqual(enabled.deactivations, 1)
        registry.setEnabled(true, id: "disabled")
        XCTAssertEqual(disabled.activations, 1)
        registry.deactivateAll()
        XCTAssertEqual(disabled.deactivations, 1)
        XCTAssertEqual(enabled.deactivations, 1)
    }

    func testOnlySwitchingAKnownPluginOffIsReported() throws {
        let (defaults, cleanup) = try makeDefaults(); defer { cleanup() }
        let registry = PluginRegistry(defaults: defaults)
        registry.register(Probe(id: "plugin", enabledByDefault: true))
        let reported = Reports()
        registry.onSwitchOff { reported.ids.append($0) }
        registry.setEnabled(true, id: "plugin")
        registry.setEnabled(false, id: "unknown")
        XCTAssertTrue(reported.ids.isEmpty)
        registry.setEnabled(false, id: "plugin")
        XCTAssertEqual(reported.ids, ["plugin"])
    }

    func testPreviouslyDisabledPluginIsNotActivatedAtLaunch() throws {
        let (defaults, cleanup) = try makeDefaults(); defer { cleanup() }
        defaults.set(false, forKey: "plugins.enabled.enabled")
        let registry = PluginRegistry(defaults: defaults)
        let plugin = Probe(id: "enabled", enabledByDefault: true)
        registry.register(plugin)
        XCTAssertEqual(plugin.activations, 0)
    }

    func testExternalDescriptorsDelegateToHostWithoutOwnPreference() throws {
        let (defaults, cleanup) = try makeDefaults(); defer { cleanup() }
        let registry = PluginRegistry(defaults: defaults)
        var state = ["room": false]
        var calls: [String] = []
        let host = PluginRegistry.ExternalHost(
            isEnabled: { state[$0] ?? false },
            setEnabled: { enabled, id in state[id] = enabled; calls.append("\(id)=\(enabled)") })
        registry.setExternal([PluginDescriptor(id: "adapter.room", name: "Room", summary: "", kinds: [.adapter],
            source: .external(adapterID: "room"), enabledByDefault: false)], host: host)
        registry.register(PluginDescriptor(id: "builtin", name: "Builtin", summary: "", kinds: [.surface]))
        XCTAssertEqual(registry.descriptors.map(\.id), ["builtin", "adapter.room"])
        XCTAssertFalse(registry.isEnabled("adapter.room"))
        registry.setEnabled(true, id: "adapter.room")
        XCTAssertEqual(calls, ["room=true"])
        XCTAssertTrue(registry.isEnabled("adapter.room"))
        XCTAssertNil(defaults.object(forKey: "plugins.enabled.adapter.room"))
    }

    func testSyncAdaptersDelegatesToSupervisorPreference() throws {
        let (defaults, cleanup) = try makeDefaults(); defer { cleanup() }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let dir = root.appendingPathComponent("room")
        let current = dir.appendingPathComponent("current")
        try FileManager.default.createDirectory(at: current, withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700])
        for url in [root, dir, current] { try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path) }
        defer { try? FileManager.default.removeItem(at: root) }
        let manifest = dir.appendingPathComponent("manifest.json")
        try JSONSerialization.data(withJSONObject: ["id": "room", "name": "Room", "executable": "current/adapter",
            "signing_identifier": "com.example.room"]).write(to: manifest)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: manifest.path)
        let executable = current.appendingPathComponent("adapter")
        try Data("#!/bin/sh\nexec /bin/cat > /dev/null\n".utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: executable.path)
        let supervisor = AdapterHostSupervisor(root: root, defaults: defaults, verify: { _, _ in })
        defer { supervisor.stopAll() }
        supervisor.refresh()
        let registry = PluginRegistry(defaults: defaults)
        registry.syncAdapters(supervisor)
        XCTAssertEqual(registry.descriptors.map(\.id), ["adapter.room"])
        XCTAssertEqual(registry.descriptors.first?.source, .external(adapterID: "room"))
        XCTAssertFalse(registry.isEnabled("adapter.room"))
        registry.setEnabled(true, id: "adapter.room")
        // The supervisor's own key is the single source of truth.
        XCTAssertEqual(defaults.object(forKey: "externalAdapter.enabled.room") as? Bool, true)
        XCTAssertNil(defaults.object(forKey: "plugins.enabled.adapter.room"))
        XCTAssertTrue(supervisor.adapters.first?.enabled == true)
        XCTAssertTrue(registry.isEnabled("adapter.room"))
        registry.setEnabled(false, id: "adapter.room")
        XCTAssertFalse(supervisor.adapters.first?.enabled == true)
        registry.setEnabled(true, id: "adapter.unknown") // unknown ids are ignored
        XCTAssertNil(defaults.object(forKey: "externalAdapter.enabled.unknown"))
    }
}
