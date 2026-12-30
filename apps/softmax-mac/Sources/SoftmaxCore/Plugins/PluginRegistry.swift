import Foundation

/// What a plugin contributes. See docs/design/softmax-mac-plugins.md.
public enum PluginKind: String, CaseIterable, Sendable {
    /// Local intent matched on the transcript before hub delivery.
    case voiceCommand
    /// Native window / runtime extension surface.
    case surface
    /// Signed external adapter process (see docs/external-adapters.md).
    case adapter
}

public struct PluginDescriptor: Identifiable, Equatable, Sendable {
    public enum Source: Equatable, Sendable {
        case builtIn
        case external(adapterID: String)
    }
    public let id: String
    public let name: String
    public let summary: String
    public let kinds: Set<PluginKind>
    public let source: Source
    public let enabledByDefault: Bool

    public init(id: String, name: String, summary: String, kinds: Set<PluginKind>,
                source: Source = .builtIn, enabledByDefault: Bool = true) {
        self.id = id; self.name = name; self.summary = summary; self.kinds = kinds
        self.source = source; self.enabledByDefault = enabledByDefault
    }
}

/// A built-in plugin implementation. The registry activates it only while enabled.
@MainActor public protocol SoftmaxPlugin: AnyObject {
    var descriptor: PluginDescriptor { get }
    func activate()
    func deactivate()
}

/// Single source of truth for plugin enablement. Built-in preferences live in the
/// injected `UserDefaults` under `plugins.enabled.<id>`; external adapters delegate
/// to `AdapterHostSupervisor.setEnabled` so its preference key stays the only one.
@MainActor public final class PluginRegistry: ObservableObject {
    /// Bridge to the adapter supervisor (kept as closures so the registry stays testable).
    public struct ExternalHost {
        public var isEnabled: (String) -> Bool
        public var setEnabled: (Bool, String) -> Void
        public init(isEnabled: @escaping (String) -> Bool, setEnabled: @escaping (Bool, String) -> Void) {
            self.isEnabled = isEnabled; self.setEnabled = setEnabled
        }
    }

    @Published public private(set) var descriptors: [PluginDescriptor] = []
    private let defaults: UserDefaults
    private var plugins: [String: any SoftmaxPlugin] = [:]
    private var active: Set<String> = []
    private var externalHost: ExternalHost?
    private var externalDescriptors: [PluginDescriptor] = []
    private var builtInDescriptors: [PluginDescriptor] = []
    private var switchOffHandlers: [@MainActor (String) -> Void] = []

    private weak var displaySurfaces: DisplaySurfaceManager?

    /// Attach before registering surface plugins; existing plugin enablement remains authoritative.
    public func attachDisplaySurfaces(_ manager: DisplaySurfaceManager) { displaySurfaces = manager }

    /// Contributions are all installed or none are; duplicate kind ownership is never replaced.
    public func registerSurfacePlugin(_ plugin: any DisplaySurfacePlugin) throws {
        guard let manager = displaySurfaces else { throw DisplaySurfaceError.pluginDisabled }
        let id = plugin.descriptor.id
        try manager.surfaceRegistry.register(plugin.surfaceKinds, owner: id, enabled: { [weak self] in
            self?.isEnabled(id) == true && self?.active.contains(id) == true
        })
        register(plugin as any SoftmaxPlugin)
    }

    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    public static func preferenceKey(_ id: String) -> String { "plugins.enabled.\(id)" }

    /// Calls `handler` with a built-in plugin's id as soon as that plugin is switched off.
    public func onSwitchOff(_ handler: @escaping @MainActor (String) -> Void) { switchOffHandlers.append(handler) }

    /// Registers a built-in descriptor (no implementation yet). Re-registering replaces it.
    public func register(_ descriptor: PluginDescriptor) {
        builtInDescriptors.removeAll { $0.id == descriptor.id }
        builtInDescriptors.append(descriptor)
        rebuild()
    }

    /// Registers a built-in implementation; it is activated now only if enabled.
    public func register(_ plugin: any SoftmaxPlugin) {
        let descriptor = plugin.descriptor
        if active.contains(descriptor.id) { deactivate(descriptor.id) }
        plugins[descriptor.id] = plugin
        register(descriptor)
        if isEnabled(descriptor.id) { activate(descriptor.id) }
    }

    /// Replaces the external descriptor set (called whenever the adapter catalog changes).
    public func setExternal(_ descriptors: [PluginDescriptor], host: ExternalHost?) {
        externalDescriptors = descriptors; externalHost = host
        rebuild()
    }

    /// Mirrors the supervisor's verified adapters as `.external` descriptors.
    public func syncAdapters(_ supervisor: AdapterHostSupervisor) {
        let mapped = supervisor.adapters.map {
            PluginDescriptor(id: "adapter.\($0.id)", name: $0.manifest.name,
                summary: "External adapter (\($0.manifest.signingIdentifier))", kinds: [.adapter],
                source: .external(adapterID: $0.id), enabledByDefault: $0.manifest.enabledByDefault)
        }
        setExternal(mapped, host: ExternalHost(
            isEnabled: { [weak supervisor] id in supervisor?.adapters.first { $0.id == id }?.enabled ?? false },
            setEnabled: { [weak supervisor] enabled, id in supervisor?.setEnabled(enabled, id: id) }))
    }

    public func descriptor(id: String) -> PluginDescriptor? { descriptors.first { $0.id == id } }

    public func isEnabled(_ id: String) -> Bool {
        guard let descriptor = descriptor(id: id) ?? builtInDescriptors.first(where: { $0.id == id }) else { return false }
        if case .external(let adapterID) = descriptor.source {
            return externalHost?.isEnabled(adapterID) ?? false
        }
        let key = Self.preferenceKey(id)
        return defaults.object(forKey: key) == nil ? descriptor.enabledByDefault : defaults.bool(forKey: key)
    }

    public func setEnabled(_ enabled: Bool, id: String) {
        guard let descriptor = descriptor(id: id) else { return }
        if case .external(let adapterID) = descriptor.source {
            externalHost?.setEnabled(enabled, adapterID)
            objectWillChange.send()
            return
        }
        defaults.set(enabled, forKey: Self.preferenceKey(id))
        if enabled { activate(id) } else {
            switchOffHandlers.forEach { $0(id) }
            deactivate(id)
        }
        objectWillChange.send()
    }

    /// Separate, local opt-in: existing System volume permission never grants app quitting.
    /// No migration from `plugins.enabled.system`; absence always means no consent.
    public static let appQuittingPreferenceKey = "plugins.system.allowAppQuitting"

    public var isAppQuittingEnabled: Bool {
        isEnabled(SystemVolumeCore.pluginID) && defaults.bool(forKey: Self.appQuittingPreferenceKey)
    }

    public func setAppQuittingEnabled(_ enabled: Bool) {
        defaults.set(enabled, forKey: Self.appQuittingPreferenceKey)
        objectWillChange.send()
    }

    /// Deactivates everything (app termination).
    public func deactivateAll() {
        for id in Array(active) { deactivate(id) }
    }

    private func activate(_ id: String) {
        guard let plugin = plugins[id], !active.contains(id) else { return }
        active.insert(id)
        plugin.activate()
    }

    private func deactivate(_ id: String) {
        guard let plugin = plugins[id], active.remove(id) != nil else { return }
        displaySurfaces?.closePresentations(owner: id)
        plugin.deactivate()
    }

    private func rebuild() {
        func rank(_ descriptor: PluginDescriptor) -> Int { descriptor.source == .builtIn ? 0 : 1 }
        descriptors = (builtInDescriptors + externalDescriptors).sorted {
            (rank($0), $0.name.lowercased(), $0.id) < (rank($1), $1.name.lowercased(), $1.id)
        }
    }
}
