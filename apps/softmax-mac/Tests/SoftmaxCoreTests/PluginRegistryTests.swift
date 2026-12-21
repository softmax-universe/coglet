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
        let supervisor = AdapterHostSupervisor(root: root, defaults: defaults, verify: { _, _ in })
        supervisor.refresh() // absent root: empty catalog
        let registry = PluginRegistry(defaults: defaults)
        registry.syncAdapters(supervisor)
        XCTAssertTrue(registry.descriptors.isEmpty)
        registry.setEnabled(true, id: "adapter.missing") // unknown ids are ignored
        XCTAssertNil(defaults.object(forKey: "externalAdapter.enabled.missing"))
    }
}
